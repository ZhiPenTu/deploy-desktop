use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use tauri::Emitter;

use super::remote_ssh::{
    explain_ssh_failure, resolve_existing_key, run_ssh_script, shell_quote,
};

const IMAGE_EXTENSIONS: [&str; 3] = ["tar", "tgz", "tar.gz"];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageFileInfo {
    pub name: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub image_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageExpectation {
    pub file_name: String,
    pub image_ref: String,
    pub file_present: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageBundleScan {
    pub input_dir: String,
    pub images_dir: String,
    pub exists: bool,
    pub files: Vec<ImageFileInfo>,
    pub total_bytes: u64,
    pub expectations: Vec<ImageExpectation>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteImageBundleStatus {
    pub bundle_dir: String,
    pub images_dir: String,
    pub exists: bool,
    pub files: Vec<ImageFileInfo>,
    pub total_bytes: u64,
    pub docker_available: bool,
    pub docker_running: bool,
    pub docker_images: Vec<String>,
    pub expectations: Vec<ImageExpectation>,
    pub missing_images: Vec<String>,
    pub free_kb: u64,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageManagerProgress {
    pub phase: String,
    pub current: usize,
    pub total: usize,
    pub file_name: String,
    pub percent: usize,
    pub message: String,
    pub finished: bool,
}

#[tauri::command]
pub async fn scan_local_image_bundle(dir: String) -> Result<ImageBundleScan, String> {
    crate::commands::blocking::run(move || scan_local_image_bundle_blocking(dir)).await
}

pub(crate) fn scan_local_image_bundle_blocking(dir: String) -> Result<ImageBundleScan, String> {
    let raw = dir.trim();
    if raw.is_empty() {
        return Err("请填写本地镜像包目录".to_string());
    }
    let (input, images_dir) = resolve_images_dir(raw);
    scan_images_dir(&input, &images_dir)
}

#[tauri::command]
pub async fn inspect_remote_image_bundle(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    bundle_dir: String,
) -> Result<RemoteImageBundleStatus, String> {
    crate::commands::blocking::run(move || {
        inspect_remote_image_bundle_blocking(host, port, user, key_path, bundle_dir)
    })
    .await
}

pub(crate) fn inspect_remote_image_bundle_blocking(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    bundle_dir: String,
) -> Result<RemoteImageBundleStatus, String> {
    let key = resolve_existing_key(key_path, &host)?;
    inspect_remote_image_bundle_inner(&host, port, &user, key.as_deref(), &bundle_dir)
}

#[tauri::command]
pub async fn upload_remote_image_bundle(
    window: tauri::Window,
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    local_dir: String,
    remote_bundle_dir: String,
    files: Vec<String>,
    overwrite: bool,
) -> Result<Vec<String>, String> {
    let target = format!("{user}@{host}:{port}");
    let uploaded = tauri::async_runtime::spawn_blocking(move || {
        upload_images_blocking(
            &window,
            &host,
            port,
            &user,
            key_path,
            &local_dir,
            &remote_bundle_dir,
            files,
            overwrite,
        )
    })
    .await
    .map_err(|e| format!("上传镜像包任务失败: {e}"))
    .and_then(|inner| inner);
    match &uploaded {
        Ok(files) => log::info!(target: "image", "上传离线镜像包到 {target}：{} 个文件", files.len()),
        Err(error) => log::error!(target: "image", "上传离线镜像包到 {target} 失败：{error}"),
    }
    uploaded
}

#[tauri::command]
pub async fn import_remote_image_bundle(
    window: tauri::Window,
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    remote_bundle_dir: String,
    files: Vec<String>,
) -> Result<Vec<String>, String> {
    let target = format!("{user}@{host}:{port}");
    let imported = tauri::async_runtime::spawn_blocking(move || {
        import_images_blocking(
            &window,
            &host,
            port,
            &user,
            key_path,
            &remote_bundle_dir,
            files,
        )
    })
    .await
    .map_err(|e| format!("导入镜像任务失败: {e}"))
    .and_then(|inner| inner);
    match &imported {
        Ok(files) => log::info!(target: "image", "目标机 {target} 导入离线镜像：{} 个文件", files.len()),
        Err(error) => log::error!(target: "image", "目标机 {target} 导入离线镜像失败：{error}"),
    }
    imported
}

#[tauri::command]
pub async fn remove_remote_image_files(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    remote_bundle_dir: String,
    files: Vec<String>,
) -> Result<String, String> {
    crate::commands::blocking::run(move || {
        remove_remote_image_files_blocking(host, port, user, key_path, remote_bundle_dir, files)
    })
    .await
}

pub(crate) fn remove_remote_image_files_blocking(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    remote_bundle_dir: String,
    files: Vec<String>,
) -> Result<String, String> {
    if files.is_empty() {
        return Err("请选择要删除的镜像包文件".to_string());
    }
    let key = resolve_existing_key(key_path, &host)?;
    let images_dir = remote_images_dir(&remote_bundle_dir);
    let mut script = String::from("set -e\n");
    let mut removed = Vec::new();
    for name in &files {
        let safe = safe_file_name(name)?;
        script.push_str(&format!(
            "rm -f -- {}\necho \"REMOVED|{}\"\n",
            shell_quote(&format!("{images_dir}/{safe}")),
            safe
        ));
        removed.push(safe);
    }
    let output = run_ssh_script(&host, port, &user, key.as_deref(), &script)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "删除目标机镜像包失败: {}",
            explain_ssh_failure(&stderr, key.as_deref())
        ));
    }
    Ok(format!("已删除目标机镜像包: {}", removed.join("、")))
}

pub(crate) fn is_images_leaf(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("images"))
}

pub(crate) fn resolve_images_dir(raw: &str) -> (PathBuf, PathBuf) {
    let input = PathBuf::from(raw.trim());
    if is_images_leaf(&input) {
        return (input.clone(), input);
    }
    let nested = input.join("images");
    if nested.is_dir() && (directory_has_images(&nested) || !directory_has_images(&input)) {
        return (input, nested);
    }
    if input.is_dir() && (directory_has_images(&input) || !input.join("bundle.json").is_file()) {
        return (input.clone(), input);
    }
    if !input.exists() {
        return (input.clone(), input);
    }
    (input.clone(), nested)
}

fn directory_has_images(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|entries| {
            entries.flatten().any(|entry| {
                entry
                    .path()
                    .is_file()
                    .then(|| entry.path())
                    .map(|path| is_image_file(&path))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn is_image_file(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    IMAGE_EXTENSIONS
        .iter()
        .any(|ext| name.ends_with(&format!(".{ext}")))
}

fn scan_images_dir(input: &Path, images_dir: &Path) -> Result<ImageBundleScan, String> {
    let expectations = expectations_for(images_dir);
    if !images_dir.is_dir() {
        return Ok(ImageBundleScan {
            input_dir: input.to_string_lossy().to_string(),
            images_dir: images_dir.to_string_lossy().to_string(),
            exists: false,
            files: Vec::new(),
            total_bytes: 0,
            expectations,
            message: format!("镜像目录不存在: {}", images_dir.display()),
        });
    }

    let mut files = Vec::new();
    let mut total_bytes = 0u64;
    if let Ok(entries) = fs::read_dir(images_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || !is_image_file(&path) {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(value) => value,
                Err(_) => continue,
            };
            let name = entry.file_name().to_string_lossy().to_string();
            total_bytes += metadata.len();
            files.push(ImageFileInfo {
                image_ref: image_ref_for(images_dir, &name),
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
    files.sort_by(|a, b| a.name.cmp(&b.name));

    let message = if files.is_empty() {
        format!("镜像目录中没有 .tar 镜像文件: {}", images_dir.display())
    } else {
        format!("共 {} 个镜像包文件", files.len())
    };

    Ok(ImageBundleScan {
        input_dir: input.to_string_lossy().to_string(),
        images_dir: images_dir.to_string_lossy().to_string(),
        exists: true,
        files,
        total_bytes,
        expectations,
        message,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct ImageManifestEntry {
    pub file: String,
    #[serde(default)]
    pub images: Vec<String>,
}

/// 读取交付包自带的镜像清单 images/images.json。
///
/// 清单由流水线生成，描述「哪个镜像包文件包含哪些镜像」，交付包的版本与镜像标签
/// 因此天然对齐，不再依赖本地 profile 手工维护 images 列表。
pub(super) fn load_image_manifest(images_dir: &Path) -> Vec<ImageManifestEntry> {
    #[derive(Deserialize)]
    struct Manifest {
        #[serde(default)]
        files: Vec<ImageManifestEntry>,
    }

    let path = images_dir.join("images.json");
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<Manifest>(&text)
        .map(|manifest| manifest.files)
        .unwrap_or_default()
}

fn expectations_for(images_dir: &Path) -> Vec<ImageExpectation> {
    let manifest = load_image_manifest(images_dir);
    if manifest.iter().any(|entry| !entry.images.is_empty()) {
        return manifest
            .iter()
            .flat_map(|entry| {
                entry.images.iter().map(move |image_ref| ImageExpectation {
                    file_name: entry.file.clone(),
                    image_ref: image_ref.clone(),
                    file_present: images_dir.join(&entry.file).is_file(),
                })
            })
            .collect();
    }

    // 没有 images.json 时按交付包声明的镜像包核对文件名。
    let Some(bundle) = images_dir
        .parent()
        .and_then(crate::commands::bundle::Bundle::load_optional)
    else {
        return Vec::new();
    };
    bundle
        .descriptor
        .images
        .iter()
        .filter(|image| !image.bundle_file.trim().is_empty())
        .filter_map(|image| {
            let file_name = std::path::Path::new(image.bundle_file.trim())
                .file_name()?
                .to_string_lossy()
                .to_string();
            Some(ImageExpectation {
                file_present: images_dir.join(&file_name).is_file(),
                file_name,
                image_ref: image.reference.clone(),
            })
        })
        .collect()
}

fn image_ref_for(images_dir: &Path, file_name: &str) -> Option<String> {
    if let Some(entry) = load_image_manifest(images_dir)
        .into_iter()
        .find(|entry| entry.file == file_name && !entry.images.is_empty())
    {
        return Some(entry.images.join("、"));
    }

    let bundle = images_dir
        .parent()
        .and_then(crate::commands::bundle::Bundle::load_optional)?;
    bundle
        .descriptor
        .images
        .iter()
        .find(|image| {
            std::path::Path::new(image.bundle_file.trim())
                .file_name()
                .map(|name| name.to_string_lossy() == file_name)
                .unwrap_or(false)
        })
        .map(|image| image.reference.clone())
}

pub(crate) fn remote_images_dir(bundle_dir: &str) -> String {
    let trimmed = bundle_dir.trim().trim_end_matches('/');
    if trimmed == "images" || trimmed.ends_with("/images") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/images")
    }
}

fn safe_file_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed == "."
        || trimmed == ".."
    {
        return Err(format!("非法的镜像包文件名: {name}"));
    }
    Ok(trimmed.to_string())
}

fn inspect_remote_image_bundle_inner(
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    bundle_dir: &str,
) -> Result<RemoteImageBundleStatus, String> {
    let bundle_dir = bundle_dir.trim().trim_end_matches('/').to_string();
    let images_dir = remote_images_dir(&bundle_dir);
    let script = format!(
        r#"set -e
IMAGES={images}
if [ -d "$IMAGES" ]; then echo "EXISTS=yes"; else echo "EXISTS=no"; fi
DF_PATH="$IMAGES"
while [ ! -d "$DF_PATH" ] && [ "$DF_PATH" != "/" ]; do DF_PATH=$(dirname "$DF_PATH"); done
echo "FREE_KB=$(df -Pk "$DF_PATH" 2>/dev/null | awk 'NR==2{{print $4}}')"
if command -v docker >/dev/null 2>&1; then echo "DOCKER_AVAILABLE=yes"; else echo "DOCKER_AVAILABLE=no"; fi
if docker info >/dev/null 2>&1; then echo "DOCKER_RUNNING=yes"; else echo "DOCKER_RUNNING=no"; fi
echo "---FILES---"
if [ -d "$IMAGES" ]; then
  find "$IMAGES" -maxdepth 1 -type f \( -name '*.tar' -o -name '*.tgz' -o -name '*.tar.gz' \) -print | sort | while IFS= read -r f; do
    printf 'FILE|%s|%s|%s\n' "$(basename "$f")" "$(stat -c '%s' "$f")" "$(stat -c '%Y' "$f")"
  done
fi
echo "---IMAGES---"
if docker info >/dev/null 2>&1; then
  docker image ls --format '{{{{.Repository}}}}:{{{{.Tag}}}}' 2>/dev/null | sort | sed 's/^/IMAGE|/'
fi
"#,
        images = shell_quote(&images_dir)
    );

    let output = run_ssh_script(host, port, user, key, &script)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "检测目标机镜像包失败: {}",
            explain_ssh_failure(&stderr, key)
        ));
    }

    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let mut exists = false;
    let mut free_kb = 0u64;
    let mut docker_available = false;
    let mut docker_running = false;
    let mut files = Vec::new();
    let mut docker_images = Vec::new();
    let mut section = String::new();

    for line in stdout.lines() {
        let line = line.trim_end();
        if line == "---FILES---" {
            section = "files".to_string();
            continue;
        }
        if line == "---IMAGES---" {
            section = "images".to_string();
            continue;
        }
        if let Some(value) = line.strip_prefix("EXISTS=") {
            exists = value == "yes";
        } else if let Some(value) = line.strip_prefix("FREE_KB=") {
            free_kb = value.trim().parse::<u64>().unwrap_or(0);
        } else if let Some(value) = line.strip_prefix("DOCKER_AVAILABLE=") {
            docker_available = value == "yes";
        } else if let Some(value) = line.strip_prefix("DOCKER_RUNNING=") {
            docker_running = value == "yes";
        } else if section == "files" {
            if let Some(rest) = line.strip_prefix("FILE|") {
                let parts: Vec<&str> = rest.split('|').collect();
                if parts.len() >= 3 {
                    files.push(ImageFileInfo {
                        name: parts[0].to_string(),
                        size_bytes: parts[1].parse::<u64>().unwrap_or(0),
                        modified_ms: parts[2]
                            .parse::<u64>()
                            .map(|secs| secs.saturating_mul(1000))
                            .unwrap_or(0),
                        image_ref: image_ref_for(Path::new(&images_dir), parts[0]),
                    });
                }
            }
        } else if section == "images" {
            if let Some(value) = line.strip_prefix("IMAGE|") {
                let value = value.trim();
                if !value.is_empty() && !value.contains("<none>") {
                    docker_images.push(value.to_string());
                }
            }
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let total_bytes = files.iter().map(|file| file.size_bytes).sum();

    let expectations: Vec<ImageExpectation> = expectations_for(Path::new(&images_dir))
        .into_iter()
        .map(|expectation| ImageExpectation {
            file_present: files.iter().any(|file| file.name == expectation.file_name),
            ..expectation
        })
        .collect();

    let missing_images: Vec<String> = expectations
        .iter()
        .map(|expectation| expectation.image_ref.clone())
        .filter(|image_ref| !docker_images.iter().any(|image| image == image_ref))
        .collect();

    let mut issues = Vec::new();
    if !exists {
        issues.push(format!("目标机镜像目录不存在: {images_dir}"));
    }
    if !docker_available {
        issues.push("目标机未安装 Docker".to_string());
    } else if !docker_running {
        issues.push("Docker 守护进程未运行".to_string());
    }
    if exists && files.is_empty() {
        issues.push("目标机镜像目录中没有 .tar 镜像文件".to_string());
    }
    if docker_running && !missing_images.is_empty() {
        issues.push(format!("{} 个镜像尚未导入 Docker", missing_images.len()));
    }

    Ok(RemoteImageBundleStatus {
        bundle_dir,
        images_dir,
        exists,
        files,
        total_bytes,
        docker_available,
        docker_running,
        docker_images,
        expectations,
        missing_images,
        free_kb,
        issues,
    })
}

fn upload_images_blocking(
    window: &tauri::Window,
    host: &str,
    port: u16,
    user: &str,
    key_path: Option<String>,
    local_dir: &str,
    remote_bundle_dir: &str,
    files: Vec<String>,
    overwrite: bool,
) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Err("请选择要上传的镜像包文件".to_string());
    }
    let key = resolve_existing_key(key_path, host)?;
    let (input, images_dir) = resolve_images_dir(local_dir.trim());
    let scan = scan_images_dir(&input, &images_dir)?;
    if !scan.exists {
        return Err(format!("本地镜像目录不存在: {}", images_dir.display()));
    }

    let remote_dir = remote_images_dir(remote_bundle_dir);
    let mkdir = run_ssh_script(host, port, user, key.as_deref(), &format!("mkdir -p {}", shell_quote(&remote_dir)))?;
    if !mkdir.status.success() {
        let stderr = String::from_utf8_lossy(&mkdir.stderr).trim().to_string();
        return Err(explain_ssh_failure(&stderr, key.as_deref()));
    }

    // 覆盖上传不需要比对远端旧文件，跳过远端摘要计算以免大镜像包拖慢部署。
    let remote_files = if overwrite {
        std::collections::HashMap::new()
    } else {
        remote_image_files(host, port, user, key.as_deref(), &remote_dir)?
    };
    let total = files.len();
    let mut messages = Vec::new();

    for (index, raw_name) in files.iter().enumerate() {
        let name = safe_file_name(raw_name)?;
        let local_path = images_dir.join(&name);
        if !local_path.is_file() {
            return Err(format!("本地镜像包文件不存在: {}", local_path.display()));
        }
        let size = fs::metadata(&local_path)
            .map(|meta| meta.len())
            .map_err(|e| format!("读取本地文件失败: {e}"))?;

        if !overwrite {
            if let Some(remote) = remote_files.get(&name) {
                let digest = crate::commands::bundle::sha256_path(&local_path)?;
                if remote.size == size && remote.sha256 == digest {
                    let message = format!("{name} 已存在且内容一致，跳过上传");
                    messages.push(message.clone());
                    emit_progress(window, "upload", index + 1, total, &name, 100, &message, false);
                    continue;
                }
            }
        }

        upload_one_image(
            window,
            host,
            port,
            user,
            key.as_deref(),
            &local_path,
            &remote_dir,
            &name,
            index + 1,
            total,
        )?;
        messages.push(format!("{name} 上传完成（{:.1} MB）", size as f64 / 1024.0 / 1024.0));
    }

    emit_progress(
        window,
        "done",
        total,
        total,
        "ALL",
        100,
        "镜像包上传完成",
        true,
    );
    Ok(messages)
}

struct RemoteImageFile {
    size: u64,
    sha256: String,
}

fn remote_image_files(
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    remote_dir: &str,
) -> Result<std::collections::HashMap<String, RemoteImageFile>, String> {
    let script = format!(
        "set -e\nDIR={}\nhash_file() {{\n  if command -v sha256sum >/dev/null 2>&1; then sha256sum \"$1\" | awk '{{print $1}}'; elif command -v shasum >/dev/null 2>&1; then shasum -a 256 \"$1\" | awk '{{print $1}}'; elif command -v openssl >/dev/null 2>&1; then openssl dgst -sha256 \"$1\" | awk '{{print $NF}}'; else printf ''; fi\n}}\nif [ -d \"$DIR\" ]; then\n  find \"$DIR\" -maxdepth 1 -type f -print | sort | while IFS= read -r f; do\n    printf 'FILE\\t%s\\t%s\\t%s\\n' \"$(basename \"$f\")\" \"$(stat -c '%s' \"$f\" 2>/dev/null || stat -f '%z' \"$f\" 2>/dev/null || printf '0')\" \"$(hash_file \"$f\")\"\n  done\nfi\n",
        shell_quote(remote_dir)
    );
    let output = run_ssh_script(host, port, user, key, &script)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(explain_ssh_failure(&stderr, key));
    }
    Ok(parse_remote_image_files(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_remote_image_files(
    output: &str,
) -> std::collections::HashMap<String, RemoteImageFile> {
    let mut files = std::collections::HashMap::new();
    for line in output.lines() {
        if let Some(rest) = line.strip_prefix("FILE\t") {
            let parts: Vec<&str> = rest.split('\t').collect();
            if parts.len() >= 3 && !parts[2].is_empty() {
                files.insert(
                    parts[0].to_string(),
                    RemoteImageFile {
                        size: parts[1].parse::<u64>().unwrap_or(0),
                        sha256: parts[2].to_ascii_lowercase(),
                    },
                );
            }
        }
    }
    files
}

#[allow(clippy::too_many_arguments)]
fn upload_one_image(
    window: &tauri::Window,
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    local: &Path,
    remote_dir: &str,
    name: &str,
    index: usize,
    total: usize,
) -> Result<(), String> {
    let size = fs::metadata(local)
        .map(|meta| meta.len())
        .map_err(|e| format!("读取本地文件失败: {e}"))?;
    let window = window.clone();
    let name = name.to_string();
    let remote = format!("{remote_dir}/{name}");
    let mut last_percent = usize::MAX;
    super::remote_update::upload_file_with_progress(
        host,
        port,
        user,
        key,
        local,
        &remote,
        Some(Box::new(move |written| {
            let percent = if size > 0 {
                ((written * 100) / size).min(100) as usize
            } else {
                100
            };
            if percent != last_percent {
                last_percent = percent;
                emit_progress(
                    &window,
                    "upload",
                    index,
                    total,
                    &name,
                    percent,
                    &format!("正在上传 {name}（{percent}%）"),
                    false,
                );
            }
        })),
    )
}

fn import_images_blocking(
    window: &tauri::Window,
    host: &str,
    port: u16,
    user: &str,
    key_path: Option<String>,
    remote_bundle_dir: &str,
    files: Vec<String>,
) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Err("请选择要导入的镜像包文件".to_string());
    }
    let key = resolve_existing_key(key_path, host)?;
    let remote_dir = remote_images_dir(remote_bundle_dir);
    let total = files.len();
    let mut loaded = Vec::new();

    for (index, raw_name) in files.iter().enumerate() {
        let name = safe_file_name(raw_name)?;
        let remote_path = format!("{remote_dir}/{name}");
        let exists = run_ssh_script(
            host,
            port,
            user,
            key.as_deref(),
            &format!("[ -f {} ] && echo yes || echo no", shell_quote(&remote_path)),
        )?;
        if String::from_utf8_lossy(&exists.stdout).trim() != "yes" {
            return Err(format!("目标机镜像包文件不存在: {remote_path}"));
        }

        emit_progress(
            window,
            "import",
            index + 1,
            total,
            &name,
            0,
            &format!("正在导入镜像 [{}/{}] {name}", index + 1, total),
            false,
        );
        let output = run_ssh_script(
            host,
            port,
            user,
            key.as_deref(),
            &format!("set -e\ndocker load -i {}\n", shell_quote(&remote_path)),
        )?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("导入镜像 {name} 失败: {stderr}"));
        }
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        loaded.push(format!("{name}: {stdout}"));
        emit_progress(
            window,
            "import",
            index + 1,
            total,
            &name,
            100,
            &format!("{name} 已导入"),
            false,
        );
    }

    emit_progress(
        window,
        "done",
        total,
        total,
        "ALL",
        100,
        "镜像导入完成",
        true,
    );
    Ok(loaded)
}

/// 服务更新时使用：上传镜像包到目标机并逐个 docker load。
///
/// 复用镜像包管理的上传与导入实现，保证进度事件、失败提示与镜像包管理页一致。
#[allow(clippy::too_many_arguments)]
pub fn push_images_blocking(
    window: &tauri::Window,
    host: &str,
    port: u16,
    user: &str,
    key_path: Option<String>,
    local_bundle_dir: &str,
    remote_bundle_dir: &str,
    files: Vec<String>,
    overwrite: bool,
) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Err("交付包 images/ 下没有可上传的镜像包".to_string());
    }
    upload_images_blocking(
        window,
        host,
        port,
        user,
        key_path.clone(),
        local_bundle_dir,
        remote_bundle_dir,
        files.clone(),
        overwrite,
    )?;
    import_images_blocking(window, host, port, user, key_path, remote_bundle_dir, files)
}

#[allow(clippy::too_many_arguments)]
fn emit_progress(
    window: &tauri::Window,
    phase: &str,
    current: usize,
    total: usize,
    file_name: &str,
    percent: usize,
    message: &str,
    finished: bool,
) {
    let _ = window.emit(
        "image-manager-progress",
        ImageManagerProgress {
            phase: phase.to_string(),
            current,
            total,
            file_name: file_name.to_string(),
            percent,
            message: message.to_string(),
            finished,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_images_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "deploy-desktop-images-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn manifest_maps_one_archive_to_multiple_images() {
        let dir = temp_images_dir("manifest");
        fs::write(dir.join("app-stack.tar.gz"), b"x").unwrap();
        fs::write(
            dir.join("images.json"),
            r#"{"schemaVersion":1,"tag":"1","files":[{"file":"app-stack.tar.gz","images":["demo/backend:1","demo/gateway:1"]}]}"#,
        )
        .unwrap();

        let expectations = expectations_for(&dir);
        assert_eq!(expectations.len(), 2);
        assert!(expectations.iter().all(|item| item.file_present));
        assert_eq!(
            image_ref_for(&dir, "app-stack.tar.gz").as_deref(),
            Some("demo/backend:1、demo/gateway:1")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_archive_from_manifest_and_marks_absent_files() {
        let dir = temp_images_dir("absent");
        fs::write(
            dir.join("images.json"),
            r#"{"schemaVersion":1,"tag":"2","files":[{"file":"missing.tar.gz","images":["demo/frontend:2"]}]}"#,
        )
        .unwrap();

        let expectations = expectations_for(&dir);
        assert_eq!(expectations.len(), 1);
        assert!(!expectations[0].file_present);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remote_image_files_keep_size_and_digest_for_upload_checks() {
        let output = "FILE\tapi.tar\t1024\tabcdef0123456789\nFILE\tbroken.tar\t10\t\n";
        let files = parse_remote_image_files(output);
        assert_eq!(files.len(), 1);
        let api = files.get("api.tar").unwrap();
        assert_eq!(api.size, 1024);
        assert_eq!(api.sha256, "abcdef0123456789");
        assert!(!files.contains_key("broken.tar"));
    }

    #[test]
    fn resolve_images_dir_never_duplicates_images_segment() {
        let base = temp_images_dir("resolve-leaf");
        let images = base.join("images");
        // 目录尚不存在时，结尾已是 images 也不得再拼一层 images。
        assert_eq!(
            resolve_images_dir(&images.to_string_lossy()).1,
            images
        );

        fs::create_dir_all(&images).unwrap();
        fs::write(images.join("app.tar"), b"tar").unwrap();
        assert_eq!(
            resolve_images_dir(&images.to_string_lossy()).1,
            images
        );
        // 传入上级目录时自动识别 images 子目录。
        assert_eq!(
            resolve_images_dir(&base.to_string_lossy()).1,
            images
        );

        // 即便存在意外的 images/images 子目录，也保持在当前 images 目录。
        fs::create_dir_all(images.join("images")).unwrap();
        assert_eq!(
            resolve_images_dir(&images.to_string_lossy()).1,
            images
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn resolve_images_dir_supports_flat_offline_dir_and_bundle_dir() {
        let base = temp_images_dir("resolve-flat");
        let flat = base.join("my-offline");
        fs::create_dir_all(&flat).unwrap();
        // 空的自定义目录直接扫描自身，不虚构 my-offline/images。
        assert_eq!(resolve_images_dir(&flat.to_string_lossy()).1, flat);

        // 自定义目录下有镜像文件，且同时存在空的 images 子目录时，优先使用包含镜像的目录。
        fs::write(flat.join("db.tar"), b"tar").unwrap();
        fs::create_dir_all(flat.join("images")).unwrap();
        assert_eq!(resolve_images_dir(&flat.to_string_lossy()).1, flat);

        // 交付包根目录含 bundle.json 且没有 images/ 时仍指向 <bundle>/images。
        let bundle = base.join("bundle");
        fs::create_dir_all(&bundle).unwrap();
        fs::write(bundle.join("bundle.json"), b"{}").unwrap();
        assert_eq!(
            resolve_images_dir(&bundle.to_string_lossy()).1,
            bundle.join("images")
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn remote_images_dir_is_idempotent() {
        assert_eq!(remote_images_dir("/opt/deploy/bundle"), "/opt/deploy/bundle/images");
        assert_eq!(remote_images_dir("/opt/deploy/bundle/"), "/opt/deploy/bundle/images");
        assert_eq!(remote_images_dir("/opt/deploy/bundle/images"), "/opt/deploy/bundle/images");
        assert_eq!(remote_images_dir("/opt/deploy/bundle/images/"), "/opt/deploy/bundle/images");
    }
}
