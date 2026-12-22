//! 制品中心：制品源、访问令牌、云效版本、交付包下载与本机缓存。
//!
//! 命令层只做参数校验和调用编排；同目录子模块分工如下：
//! `store` 管配置与凭据，`yunxiao` 管云端字段映射，`cache` 管本机版本缓存，
//! `download` 管下载、解包与清理。

use std::fs;
use std::path::Path;
use std::process::Command;

use tauri::{ipc::Channel, AppHandle};

mod cache;
mod download;
mod model;
mod store;
mod yunxiao;

pub(crate) use cache::bundles_dir;
pub(crate) use download::MAX_ARTIFACT_BYTES;
use cache::*;
use download::*;
use model::*;
use store::*;
use yunxiao::*;

/// 交付包缓存目录用制品源标识命名；USB 中转等页面据此展示可读的来源名称。
/// 配置损坏时只失去名称展示，不影响交付包本身。
pub(crate) fn artifact_source_names(app: &AppHandle) -> Vec<(String, String)> {
    load_sources(app)
        .unwrap_or_default()
        .into_iter()
        .map(|source| (source.id, source.name))
        .collect()
}

#[tauri::command]
pub fn list_artifact_sources(app: AppHandle) -> Result<Vec<ArtifactSource>, String> {
    let _ = migrate_legacy_tokens(&app);
    let dir = config_dir(&app)?;
    let mut sources = load_sources(&app)?;
    for source in sources.iter_mut() {
        source.has_token = source_token(&dir, source)?.is_some();
        attach_source_cache(&dir, source);
    }
    Ok(sources)
}

#[tauri::command]
pub fn list_artifact_tokens(app: AppHandle) -> Result<Vec<ArtifactTokenView>, String> {
    let _ = migrate_legacy_tokens(&app);
    let dir = config_dir(&app)?;
    let tokens = read_token_library(&dir)?;
    let sources = load_sources(&app)?;
    tokens
        .iter()
        .map(|token| token_view(&dir, token, &sources))
        .collect()
}

#[tauri::command]
pub fn save_artifact_token(
    app: AppHandle,
    token: ArtifactTokenInput,
) -> Result<ArtifactTokenView, String> {
    let dir = config_dir(&app)?;
    let name = token.name.trim().to_string();
    if name.is_empty() {
        return Err("请填写令牌名称".to_string());
    }

    let mut tokens = read_token_library(&dir)?;
    let requested = token.id.trim().to_string();
    let existing = if requested.is_empty() {
        None
    } else {
        match tokens.iter().position(|item| item.id == requested) {
            Some(index) => Some(index),
            None => return Err("该令牌已不存在，请重新选择".to_string()),
        }
    };
    if tokens
        .iter()
        .enumerate()
        .any(|(index, item)| Some(index) != existing && item.name == name)
    {
        return Err("已有同名令牌，请换一个名称".to_string());
    }

    let value = token
        .token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if existing.is_none() && value.is_none() {
        return Err("请填写云效个人访问令牌".to_string());
    }

    let id = match existing {
        Some(index) => tokens[index].id.clone(),
        None => new_token_id(&tokens),
    };
    if let Some(value) = value {
        secret_set(&dir, &token_secret_key(&id), value)?;
    }

    let now = now_millis() as u64;
    let record = ArtifactToken {
        created_at: existing
            .map(|index| tokens[index].created_at)
            .unwrap_or(now),
        id,
        name,
        updated_at: now,
    };
    match existing {
        Some(index) => tokens[index] = record.clone(),
        None => tokens.push(record.clone()),
    }
    write_token_library(&dir, &tokens)?;

    let sources = load_sources(&app)?;
    token_view(&dir, &record, &sources)
}

#[tauri::command]
pub fn delete_artifact_token(app: AppHandle, id: String) -> Result<(), String> {
    let dir = config_dir(&app)?;
    let id = id.trim().to_string();
    if id.is_empty() {
        return Err("请选择要删除的令牌".to_string());
    }

    let sources = load_sources(&app)?;
    let in_use = sources
        .iter()
        .filter(|source| source.token_id.trim() == id)
        .count();
    if in_use > 0 {
        return Err(format!(
            "该令牌仍被 {in_use} 个制品源使用，请先为这些制品源更换令牌"
        ));
    }

    let mut tokens = read_token_library(&dir)?;
    let before = tokens.len();
    tokens.retain(|item| item.id != id);
    if tokens.len() == before {
        return Err("该令牌已不存在".to_string());
    }
    write_token_library(&dir, &tokens)?;
    secret_delete(&dir, &token_secret_key(&id))?;
    Ok(())
}

#[tauri::command]
pub async fn lookup_yunxiao_pipeline_info(
    app: AppHandle,
    input: YunxiaoPipelineLookupInput,
) -> Result<YunxiaoPipelineInfo, String> {
    let org_id = input.org_id.trim().to_string();
    let pipeline_id = input.pipeline_id.trim().to_string();
    if org_id.is_empty() || pipeline_id.is_empty() {
        return Err("请先填写组织 ID 和流水线 ID".to_string());
    }
    let dir = config_dir(&app)?;
    let token = if let Some(raw) = input
        .token
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        raw.to_string()
    } else if !input.token_id.trim().is_empty() {
        stored_token(&dir, input.token_id.trim())?
            .ok_or_else(|| "所选访问令牌内容缺失，请先在设置中补充令牌".to_string())?
    } else if !input.source_id.trim().is_empty() {
        secret_get(&dir, input.source_id.trim())?
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "未找到该制品源保存的访问令牌，请选择或新建令牌".to_string())?
    } else {
        return Err("请先选择访问令牌".to_string());
    };

    tauri::async_runtime::spawn_blocking(move || {
        yunxiao::lookup_yunxiao_pipeline_info(&token, &org_id, &pipeline_id)
    })
    .await
    .map_err(|e| format!("读取流水线信息失败：{e}"))?
}

#[tauri::command]
pub fn save_artifact_source(
    app: AppHandle,
    source: ArtifactSourceInput,
) -> Result<ArtifactSource, String> {
    let dir = config_dir(&app)?;
    let name = source.name.trim().to_string();
    if name.is_empty() {
        return Err("请填写制品源名称".to_string());
    }
    let kind = if source.kind.trim().is_empty() {
        "yunxiaoFlow".to_string()
    } else {
        source.kind.trim().to_string()
    };
    if kind == "yunxiaoFlow" {
        if source.org_id.trim().is_empty() || source.pipeline_id.trim().is_empty() {
            return Err("云效流水线制品源需要填写组织 ID 与流水线 ID".to_string());
        }
    } else if kind == "url" && source.download_url.trim().is_empty() {
        return Err("直接下载源需要填写下载地址".to_string());
    } else if kind != "yunxiaoFlow" && kind != "url" {
        return Err(format!("不支持的制品源类型：{kind}"));
    }
    if kind == "url" {
        validate_artifact_version(&source.version)?;
    }

    let is_new = source.id.trim().is_empty();
    let id = if is_new {
        format!("src-{:x}", now_millis())
    } else {
        source.id.trim().to_string()
    };
    validate_source_id(&id)?;

    let token_id = if kind == "yunxiaoFlow" {
        source.token_id.trim().to_string()
    } else {
        String::new()
    };
    if !token_id.is_empty() {
        let known = read_token_library(&dir)?
            .iter()
            .any(|token| token.id == token_id);
        if !known {
            return Err("所选访问令牌已不存在，请重新选择".to_string());
        }
        // 绑定令牌库后不再保留按制品源保存的旧令牌。
        secret_delete(&dir, &id)?;
    }

    let mut record = ArtifactSource {
        id: id.clone(),
        name,
        version: if kind == "url" {
            source.version.trim().to_string()
        } else {
            String::new()
        },
        kind,
        org_id: source.org_id.trim().to_string(),
        pipeline_id: source.pipeline_id.trim().to_string(),
        artifact_name: if source.artifact_name.trim().is_empty() {
            "deploy-bundle".to_string()
        } else {
            source.artifact_name.trim().to_string()
        },
        download_url: source.download_url.trim().to_string(),
        token_id,
        has_token: false,
        ..Default::default()
    };
    record.has_token = source_token(&dir, &record)?.is_some();

    update_sources(&app, |sources| {
        if is_new {
            if sources.iter().any(|item| item.id == id) {
                return Err("另一个制品源正在创建，请重试".to_string());
            }
            sources.push(record.clone());
        } else {
            let existing = sources
                .iter_mut()
                .find(|item| item.id == id)
                .ok_or_else(|| "制品源已不存在，请刷新后重试".to_string())?;
            record.cache_scope_changed = existing.cache_scope_changed;
            if archive_source_key(&record) == archive_source_key(existing) {
                record.last_version.clone_from(&existing.last_version);
                record.last_bundle_dir.clone_from(&existing.last_bundle_dir);
            } else {
                record.cache_scope_changed = true;
            }
            *existing = record.clone();
        }
        Ok(())
    })?;
    attach_source_cache(&dir, &mut record);
    Ok(record)
}

#[tauri::command]
pub fn delete_artifact_source(app: AppHandle, id: String) -> Result<(), String> {
    let dir = config_dir(&app)?;
    update_sources(&app, |sources| {
        sources.retain(|item| item.id != id);
        Ok(())
    })?;
    secret_delete(&dir, &id)?;
    remove_release_cache(&dir, &id);
    Ok(())
}

#[tauri::command]
pub async fn list_artifact_releases(
    app: AppHandle,
    id: String,
    page: Option<u32>,
) -> Result<ArtifactReleasePage, String> {
    tauri::async_runtime::spawn_blocking(move || list_artifact_releases_blocking(app, id, page))
        .await
        .map_err(|error| format!("读取制品版本失败：{error}"))?
}

/// 读取上次成功获取的版本列表以及本机已解包的交付包，用于先渲染页面。
#[tauri::command]
pub async fn list_cached_artifact_releases(
    app: AppHandle,
    id: String,
) -> Result<ArtifactReleasePage, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = id.trim().to_string();
        if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") {
            return Err("非法的制品源标识".to_string());
        }
        let config_root = config_dir(&app)?;
        let sources = load_sources(&app)?;
        let source = sources
            .iter()
            .find(|item| item.id == id)
            .ok_or_else(|| "制品源不存在".to_string())?;
        Ok(cached_release_page(&config_root, source))
    })
    .await
    .map_err(|error| format!("读取本地制品缓存失败：{error}"))?
}

#[tauri::command]
pub async fn fetch_artifact_release(
    app: AppHandle,
    id: String,
    run_id: Option<i64>,
) -> Result<ArtifactRelease, String> {
    crate::commands::blocking::run(move || fetch_artifact_release_blocking(app, id, run_id)).await
}

#[tauri::command]
pub async fn download_artifact(
    app: AppHandle,
    id: String,
    release: ArtifactRelease,
    on_event: Channel<DownloadProgress>,
) -> Result<ArtifactDownload, String> {
    crate::commands::blocking::run(move || download_artifact_blocking(app, id, release, on_event))
        .await
}

#[tauri::command]
pub async fn prepare_local_artifact_bundle(
    app: AppHandle,
    path: String,
) -> Result<ArtifactBundle, String> {
    if path.trim().is_empty() {
        return Err("请先选择交付包文件或目录".to_string());
    }
    let cache_root = cache::bundles_dir(&config_dir(&app)?).join("local");
    tauri::async_runtime::spawn_blocking(move || {
        prepare_local_bundle(Path::new(path.trim()), &cache_root)
    })
    .await
    .map_err(|e| format!("制品准备失败，请重试：{e}"))?
}

/// 删除某个制品源在本机缓存的全部交付包。
///
/// 只允许删除应用配置目录下 bundles/<id> 的内容；删除后清空索引里的
/// lastVersion / lastBundleDir，界面上该行不再显示"使用已下载"。
#[tauri::command]
pub async fn delete_local_bundle(app: AppHandle, id: String) -> Result<LocalBundleRemoval, String> {
    crate::commands::blocking::run(move || delete_local_bundle_blocking(app, id)).await
}

#[tauri::command]
pub async fn open_artifact_bundle(app: AppHandle, id: String) -> Result<ArtifactBundle, String> {
    crate::commands::blocking::run(move || open_cached_bundle(app, &id, None)).await
}

#[tauri::command]
pub async fn open_artifact_bundle_version(
    app: AppHandle,
    id: String,
    version: String,
) -> Result<ArtifactBundle, String> {
    crate::commands::blocking::run(move || open_cached_bundle(app, &id, Some(&version))).await
}

fn open_cached_bundle(app: AppHandle, id: &str, version: Option<&str>) -> Result<ArtifactBundle, String> {
    let id = id.trim();
    validate_source_id(id)?;
    let _guard = BUNDLE_CACHE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let config_root = config_dir(&app)?;
    let source = load_sources(&app)?
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| "制品源不存在".to_string())?;
    let local_version = match version {
        Some(version) => version.to_string(),
        None => {
            let mut local = source.clone();
            attach_source_cache(&config_root, &mut local);
            local.last_version
        }
    };
    let version = validate_artifact_version(&local_version)?;
    let bundle = prepare_cached_bundle(&config_root, &source, version)?;
    update_sources(&app, |sources| {
        let current = current_source(sources, &source)?;
        current.last_version.clone_from(&bundle.version);
        current.last_bundle_dir.clone_from(&bundle.dir);
        Ok(())
    })?;
    Ok(bundle)
}

fn validate_source_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains('/') || id.contains('\\') || id.contains("..") || id == "." || id.contains(':') {
        return Err("非法的制品源标识".to_string());
    }
    Ok(())
}

#[tauri::command]
pub async fn open_external_url(url: String) -> Result<(), String> {
    crate::commands::blocking::run(move || open_external_url_blocking(url)).await
}

pub(crate) fn open_external_url_blocking(url: String) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url.trim()).map_err(|_| "链接格式无效".to_string())?;
    if parsed.scheme() != "https" {
        return Err("仅允许打开 HTTPS 链接".to_string());
    }
    let host = parsed.host_str().unwrap_or_default();
    let allowed = host == "flow.aliyun.com"
        || host.ends_with(".aliyun.com")
        || host.ends_with(".aliyuncs.com");
    if !allowed {
        return Err("链接域名不在允许范围内".to_string());
    }

    #[cfg(target_os = "macos")]
    let status = Command::new("open").arg(parsed.as_str()).status();
    #[cfg(target_os = "windows")]
    let status = {
        let mut command = Command::new("rundll32.exe");
        crate::core::process::hide_console(&mut command);
        command
            .args(["url.dll,FileProtocolHandler", parsed.as_str()])
            .status()
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let status = Command::new("xdg-open").arg(parsed.as_str()).status();

    status.map_err(|e| format!("打开浏览器失败：{e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use serde_json::{json, Value};

    /// 按目录实际内容生成 v2 bundle.json，避免测试手写文件摘要。
    fn write_v2_bundle(dir: &Path, version: &str) {
        let mut files: Vec<serde_json::Value> = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(current) = stack.pop() {
            let Ok(entries) = fs::read_dir(&current) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let relative = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                if relative == "bundle.json" {
                    continue;
                }
                let bytes = fs::read(&path).unwrap();
                files.push(json!({
                    "path": relative,
                    "size": bytes.len(),
                    "sha256": crate::commands::bundle::sha256_hex(&bytes),
                }));
            }
        }
        files.sort_by(|left, right| {
            left["path"]
                .as_str()
                .unwrap_or_default()
                .cmp(right["path"].as_str().unwrap_or_default())
        });
        let manifest = json!({
            "apiVersion": "deploy.desktop/bundle/v2",
            "kind": "DeploymentBundle",
            "metadata": { "product": "demo", "version": version, "commitShort": "test",
                "commit": "", "branch": "main", "builtAt": "" },
            "runtime": { "type": "compose", "compose": "deploy/docker-compose.yml",
                "containerPrefix": "demo", "services": [] },
            "components": [{ "key": "app", "label": "应用", "artifacts": ["jar", "dist"], "services": [] }],
            "artifacts": [
                { "key": "jar", "source": "app/server.jar", "root": "install",
                  "path": "server/server.jar", "type": "file" },
                { "key": "dist", "source": "app/frontend-dist", "root": "deploy",
                  "path": "frontend_dist", "type": "dir" },
                { "key": "compose", "source": "deploy/docker-compose.yml", "root": "deploy",
                  "path": "docker-compose.yml", "type": "file" }
            ],
            "images": [],
            "plan": { "steps": [] },
            "files": files,
        });
        fs::write(
            dir.join("bundle.json"),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn local_artifact_archive_is_prepared_without_overwriting_source() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("local-artifact-{}-{stamp}", std::process::id()));
        let source = root.join("source");
        fs::create_dir_all(source.join("app/frontend-dist")).unwrap();
        fs::create_dir_all(source.join("deploy")).unwrap();
        fs::write(source.join("app/server.jar"), "artifact").unwrap();
        fs::write(source.join("app/frontend-dist/index.html"), "frontend").unwrap();
        fs::write(source.join("deploy/docker-compose.yml"), "services: {}\n").unwrap();
        write_v2_bundle(&source, "2");
        let archive = root.join("bundle.tgz");
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .arg(".")
            .status()
            .unwrap()
            .success());
        let prepared = prepare_local_bundle(&archive, &root.join("cache")).unwrap();
        assert_eq!(prepared.version, "2");
        assert_eq!(prepared.files, 3);
        assert!(Path::new(&prepared.dir)
            .join("deploy/docker-compose.yml")
            .is_file());
        assert_eq!(
            fs::read_to_string(source.join("app/server.jar")).unwrap(),
            "artifact"
        );
        let cache_count = fs::read_dir(root.join("cache")).unwrap().count();
        fs::remove_file(source.join("bundle.json")).unwrap();
        let invalid = root.join("invalid.tgz");
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&invalid)
            .arg("-C")
            .arg(&source)
            .arg(".")
            .status()
            .unwrap()
            .success());
        assert!(prepare_local_bundle(&invalid, &root.join("cache")).is_err());
        assert_eq!(
            fs::read_dir(root.join("cache")).unwrap().count(),
            cache_count
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_bundle_is_rejected_with_regeneration_hint() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("legacy-artifact-{}-{stamp}", std::process::id()));
        fs::create_dir_all(root.join("deploy")).unwrap();
        fs::write(root.join("deploy/docker-compose.yml"), "services: {}\n").unwrap();
        fs::write(
            root.join("bundle.json"),
            r#"{"version":"7","mode":"file","components":["backend"]}"#,
        )
        .unwrap();
        assert!(prepare_local_bundle(&root, &root.join("cache")).is_err());
        assert!(
            !root.join("cache").exists()
                || fs::read_dir(root.join("cache")).unwrap().next().is_none()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn local_artifact_rejects_links_before_reading_package_files() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("local-artifact-link-{stamp}"));
        fs::create_dir_all(root.join("source")).unwrap();
        fs::write(root.join("outside.txt"), "outside").unwrap();
        std::os::unix::fs::symlink(root.join("outside.txt"), root.join("source/link")).unwrap();
        assert!(prepare_local_bundle(&root.join("source"), &root.join("cache")).is_err());
        let archive = root.join("bundle.tgz");
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(root.join("source"))
            .arg(".")
            .status()
            .unwrap()
            .success());
        assert!(prepare_local_bundle(&archive, &root.join("cache")).is_err());
        assert_eq!(
            fs::read_to_string(root.join("outside.txt")).unwrap(),
            "outside"
        );
        assert!(fs::read_dir(root.join("cache")).unwrap().next().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    fn source(kind: &str, url: &str) -> ArtifactSource {
        ArtifactSource {
            kind: kind.to_string(),
            download_url: url.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn rejects_plain_http() {
        let item = source("yunxiaoFlow", "");
        assert!(validate_download_url("http://example.com/a.tgz", &item).is_err());
    }

    #[test]
    fn allows_aliyun_hosts_for_flow_source() {
        let item = source("yunxiaoFlow", "");
        assert!(validate_download_url("https://flow.aliyuncs.com/a.tgz", &item).is_ok());
        assert!(validate_download_url("https://oss-cn-hangzhou.aliyuncs.com/a.tgz", &item).is_ok());
    }

    #[test]
    fn rejects_foreign_host_for_flow_source() {
        let item = source("yunxiaoFlow", "");
        assert!(validate_download_url("https://example.com/a.tgz", &item).is_err());
    }

    #[test]
    fn url_source_must_match_configured_address() {
        let item = source("url", "https://files.example.com/bundle.tgz");
        assert!(validate_download_url("https://files.example.com/bundle.tgz", &item).is_ok());
        assert!(validate_download_url("https://files.example.com/other.tgz", &item).is_err());
    }

    #[test]
    fn md5_matches_known_vector() {
        use md5::{Digest, Md5};
        let digest: String = Md5::digest(b"abc")
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(digest, "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn extracts_artifact_from_nested_job_result() {
        let inner = serde_json::json!({
            "artifact": "deploy-bundle.tgz",
            "md5": "9de586e2c53cf541d46f118f31007f6c",
            "version": "5",
            "repoId": "flow_generic_repo",
            "downloadUrl": "https://packages.aliyun.com/api/protocol/org/generic/repo/files/deploy-bundle",
            "type": "packages"
        });
        let outer = serde_json::json!({
            "data": {
                "build_stage-build_job-upload_step.dynamic_output.deploy-bundle": inner.to_string()
            }
        });
        let detail = serde_json::json!({
            "status": "SUCCESS",
            "stages": [{
                "stageInfo": {
                    "startTime": 1792405759000i64,
                    "jobs": [{ "result": outer.to_string() }]
                }
            }],
            "outputsToEnv.CI_COMMIT_ID": "952e9dc"
        });

        let artifact = pick_artifact(&detail, "deploy-bundle").expect("应能取到制品");
        assert_eq!(json_str(&artifact, "version"), "5");
        assert_eq!(
            json_str(&artifact, "md5"),
            "9de586e2c53cf541d46f118f31007f6c"
        );
        assert_eq!(find_key_i64(&detail, "startTime"), 1792405759000);
        assert_eq!(
            find_key_string(&detail, "CI_COMMIT_ID").as_deref(),
            Some("952e9dc")
        );
        assert!(validate_download_url(
            json_str(&artifact, "downloadUrl"),
            &source("yunxiaoFlow", "")
        )
        .is_ok());
    }

    #[test]
    fn flow_release_requires_matching_name_and_version() {
        let mut item = source("yunxiaoFlow", "");
        item.artifact_name = "deploy-bundle".to_string();
        let mut detail = serde_json::json!({
            "status": "SUCCESS",
            "artifacts": [{
                "artifact": "deploy-bundle-other.tgz",
                "version": "8-a1b2c3d",
                "downloadUrl": "https://packages.aliyun.com/bundle.tgz",
                "md5": "abc",
                "type": "packages"
            }]
        });
        assert!(release_from_flow_detail(&item, 8, &detail)
            .unwrap()
            .is_none());
        detail["artifacts"][0]["artifact"] = "deploy-bundle.tgz".into();
        let release = release_from_flow_detail(&item, 8, &detail)
            .unwrap()
            .unwrap();
        assert_eq!(release.version, "8-a1b2c3d");
        detail["artifacts"][0]["version"] = 7.into();
        assert_eq!(
            release_from_flow_detail(&item, 7, &detail)
                .unwrap()
                .unwrap()
                .version,
            "7"
        );
        detail["artifacts"][0]["version"] = Value::Null;
        assert!(release_from_flow_detail(&item, 8, &detail)
            .unwrap_err()
            .contains("缺少版本号"));
    }

    #[test]
    fn url_release_uses_configured_version_instead_of_cached_version() {
        let mut item = source("url", "https://files.example.com/bundle.tgz");
        assert!(url_release(&item).is_err());
        item.last_version = "7".to_string();
        assert_eq!(url_release(&item).unwrap().version, "7");
        item.version = "8-a1b2c3d".to_string();
        assert_eq!(url_release(&item).unwrap().version, "8-a1b2c3d");
        for invalid in ["", "manual", "..", "../8", "/8", "8/other", "8\\other"] {
            assert!(validate_artifact_version(invalid).is_err());
        }
    }

    #[test]
    fn mismatched_archive_keeps_previous_cache_and_is_not_marked_downloaded() {
        let root =
            std::env::temp_dir().join(format!("deploy-version-check-{}", std::process::id()));
        let fixture = root.join("fixture");
        let cached = root.join("bundles/src-test/8-a1b2c3d");
        fs::create_dir_all(fixture.join("app/frontend-dist")).unwrap();
        fs::create_dir_all(fixture.join("deploy")).unwrap();
        fs::create_dir_all(&cached).unwrap();
        fs::write(cached.join("previous.txt"), "preserve").unwrap();
        fs::write(fixture.join("app/server.jar"), "jar").unwrap();
        fs::write(fixture.join("app/frontend-dist/index.html"), "html").unwrap();
        fs::write(fixture.join("deploy/docker-compose.yml"), "services: {}").unwrap();
        write_v2_bundle(&fixture, "7");
        let archive = root.join("bundle.tgz");
        let status = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&fixture)
            .args(["app", "deploy", "bundle.json"])
            .status()
            .unwrap();
        assert!(status.success());
        let error = install_artifact_archive(&archive, &cached, "8-a1b2c3d").unwrap_err();
        assert!(error.contains("版本不匹配"));
        assert_eq!(
            fs::read_to_string(cached.join("previous.txt")).unwrap(),
            "preserve"
        );

        let mut item = source("yunxiaoFlow", "");
        item.id = "src-test".to_string();
        let release = ArtifactRelease {
            version: "8-a1b2c3d".to_string(),
            ..Default::default()
        };
        assert!(cached_bundle_dir(&root, &item, &release).is_none());
        write_v2_bundle(&fixture, "8-a1b2c3d");
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&fixture)
            .args(["app", "deploy", "bundle.json"])
            .status()
            .unwrap()
            .success());
        let installed = install_artifact_archive(&archive, &cached, "8-a1b2c3d").unwrap();
        assert_eq!(installed.version, "8-a1b2c3d");
        assert!(!cached.join("previous.txt").exists());
        assert_eq!(cached_bundle_dir(&root, &item, &release), Some(cached));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn downloaded_archive_is_extracted_only_when_it_is_used() {
        let root = cache_root("lazy-extract");
        let fixture = root.join("fixture");
        fs::create_dir_all(fixture.join("app/frontend-dist")).unwrap();
        fs::create_dir_all(fixture.join("deploy")).unwrap();
        fs::write(fixture.join("app/server.jar"), "jar").unwrap();
        fs::write(fixture.join("app/frontend-dist/index.html"), "html").unwrap();
        fs::write(fixture.join("deploy/docker-compose.yml"), "services: {}").unwrap();
        write_v2_bundle(&fixture, "8-a1b2c3d");

        let archive = root.join("bundles/src-lazy/8-a1b2c3d.tgz");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        let incoming = root.join("incoming.tgz");
        let source = ArtifactSource {
            id: "src-lazy".to_string(),
            kind: "url".to_string(),
            version: "8-a1b2c3d".to_string(),
            download_url: "https://example.com/original.tgz".to_string(),
            ..cache_source()
        };
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&incoming)
            .arg("-C")
            .arg(&fixture)
            .args(["app", "deploy", "bundle.json"])
            .status()
            .unwrap()
            .success());

        let original = fs::read(&incoming).unwrap();
        let index = index_downloaded_archive(&incoming, &source, "8-a1b2c3d").unwrap();
        fs::copy(&incoming, &archive).unwrap();
        fs::write(
            archive.with_extension("meta.json"),
            serde_json::to_string(&index.metadata).unwrap(),
        )
        .unwrap();
        let mut changed_pipeline = ArtifactSource {
            kind: "yunxiaoFlow".to_string(),
            cache_scope_changed: true,
            ..source.clone()
        };
        let legacy_dir = root.join("bundles/src-lazy/8-a1b2c3d");
        install_artifact_archive(&archive, &legacy_dir, "8-a1b2c3d").unwrap();
        assert!(prepare_cached_bundle(&root, &changed_pipeline, "8-a1b2c3d").is_err());
        attach_source_cache(&root, &mut changed_pipeline);
        assert!(!changed_pipeline.local_cache_dir.is_empty());
        assert!(changed_pipeline.last_bundle_archive.is_empty());
        fs::remove_dir_all(legacy_dir).unwrap();
        save_downloaded_archive(&incoming, &archive, &index).unwrap();
        assert_eq!(fs::read(&archive).unwrap(), original);
        assert!(!archive.parent().unwrap().join(".prepared").exists());
        let metadata = crate::commands::bundle::archive_metadata(&archive).unwrap();
        assert_eq!(metadata.version, "8-a1b2c3d");
        assert!(!root.join("bundles/src-lazy/8-a1b2c3d").exists());
        let release = ArtifactRelease {
            version: "8-a1b2c3d".to_string(),
            ..Default::default()
        };
        assert_eq!(
            cached_bundle_archive(&root, &source, &release),
            Some(archive.clone())
        );
        assert!(cached_bundle_dir(&root, &source, &release).is_none());
        let mut edited = source.clone();
        edited.download_url = "https://example.com/replacement.tgz".to_string();
        let page = cached_release_page(&root, &edited);
        assert_eq!(page.items.len(), 1);
        assert!(page.items[0].local_archive.is_empty());
        assert!(prepare_cached_bundle(&root, &edited, "8-a1b2c3d").is_err());

        // 使用时才解压并完整校验，原包本身保持不动。
        let bundle = prepare_cached_bundle(&root, &source, "8-a1b2c3d").unwrap();
        assert_eq!(bundle.version, "8-a1b2c3d");
        let dir = PathBuf::from(&bundle.dir);
        assert!(dir.join("bundle.json").is_file());
        assert!(dir.join("app/server.jar").is_file());
        assert!(archive.is_file());
        let mut other_version = source.clone();
        other_version.last_version = "9-ffffffff".to_string();
        assert_eq!(
            cached_bundle_dir(&root, &other_version, &release),
            Some(dir.clone())
        );

        // 已解压目录下次直接复用，不再重新解压。
        fs::write(&incoming, &original).unwrap();
        save_downloaded_archive(&incoming, &archive, &index).unwrap();
        assert_eq!(cached_bundle_dir(&root, &source, &release), Some(dir.clone()));
        let again = prepare_cached_bundle(&root, &source, "8-a1b2c3d").unwrap();
        assert_eq!(again.dir, bundle.dir);

        fs::write(fixture.join("app/server.jar"), "new jar").unwrap();
        write_v2_bundle(&fixture, "8-a1b2c3d");
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&incoming)
            .arg("-C")
            .arg(&fixture)
            .args(["app", "deploy", "bundle.json"])
            .status()
            .unwrap()
            .success());
        assert!(index_downloaded_archive(&incoming, &source, "9-ffffffff").is_err());
        assert_eq!(fs::read(&archive).unwrap(), original);
        let replacement_index = index_downloaded_archive(&incoming, &source, "8-a1b2c3d").unwrap();
        save_downloaded_archive(&incoming, &archive, &replacement_index).unwrap();
        assert!(cached_bundle_dir(&root, &source, &release).is_none());
        assert_eq!(fs::read_to_string(dir.join("app/server.jar")).unwrap(), "jar");
        let replacement = prepare_cached_bundle(&root, &source, "8-a1b2c3d").unwrap();
        assert_ne!(replacement.dir, bundle.dir);
        assert_eq!(
            cached_bundle_dir(&root, &other_version, &release),
            Some(PathBuf::from(&replacement.dir))
        );
        assert_eq!(fs::read_to_string(Path::new(&replacement.dir).join("app/server.jar")).unwrap(), "new jar");

        // 原包被清理后仍可用已解压目录；既无原包也无目录时明确报错。
        fs::remove_file(&archive).unwrap();
        assert_eq!(
            cached_bundle_dir(&root, &other_version, &release),
            Some(PathBuf::from(&replacement.dir))
        );
        assert!(cached_bundle_dir(&root, &edited, &release).is_none());
        fs::remove_file(archive.with_extension("meta.json")).unwrap();
        let mut bound = source.clone();
        bound.last_version = "manual".to_string();
        bound.last_bundle_dir = bundle.dir.clone();
        attach_source_cache(&root, &mut bound);
        assert_eq!(bound.last_version, "8-a1b2c3d");
        assert_eq!(bound.last_bundle_dir, bundle.dir);
        assert_eq!(
            prepare_cached_bundle(&root, &bound, "8-a1b2c3d")
                .unwrap()
                .dir,
            bundle.dir
        );
        assert!(prepare_cached_bundle(&root, &source, "9-ffffffff").is_err());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_unsafe_archive_entries() {
        assert!(is_safe_entry("app/server.jar"));
        assert!(is_safe_entry("bundle.json"));
        assert!(!is_safe_entry("/etc/passwd"));
        assert!(!is_safe_entry("../../etc/passwd"));
        assert!(!is_safe_entry("app/../../x"));
        assert!(!is_safe_entry("C:/Windows/system32"));
        assert!(!is_safe_entry("..\\x"));
        assert!(!is_safe_entry(""));
        assert!(!is_safe_entry("app/\0server.jar"));
        assert!(!is_safe_entry("app/NUL"));
        assert!(!is_safe_entry("app/con.txt"));
        assert!(!is_safe_entry("app/aux.tar.gz"));
        assert!(!is_safe_entry("app/COM1"));
        assert!(!is_safe_entry("app/file."));
        assert!(!is_safe_entry("app/file "));
        assert!(!is_safe_entry("app/a:b"));
        assert!(!is_safe_entry("app/NUL .txt"));
        assert!(!is_safe_entry("app/COM1 .txt"));
        assert!(!is_safe_entry("app/COM¹.txt"));
        assert!(!is_safe_entry("app/LPT¹.txt"));
        assert!(!is_safe_entry("app/a\\b"));
        assert!(!is_safe_entry("app/a*b"));
        assert!(!is_safe_entry("app/a?b"));
        assert!(!is_safe_entry("app/a|b"));
        assert!(!is_safe_entry("app/a<b"));
        assert!(!is_safe_entry("app/a>b"));
        assert!(!is_safe_entry("app/a\"b"));
        assert!(!is_safe_entry("app/a\u{1}b"));
        assert!(is_safe_entry("app/common.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn extracted_modes_drop_group_and_other_write() {
        assert_eq!(permission_mode(0o666, 0o644), 0o644);
        assert_eq!(permission_mode(0o777, 0o644), 0o755);
        assert_eq!(permission_mode(0o400, 0o644), 0o400);
        assert_eq!(permission_mode(0, 0o644), 0o644);
    }

    fn write_test_archive(path: &Path, files: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        for (name, data) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            builder.append_data(&mut header, name, *data).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn extracts_archive_with_non_ascii_names() {
        let root = std::env::temp_dir().join(format!("deploy-unicode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("bundle.tgz");
        write_test_archive(
            &archive,
            &[
                ("bundle.json", b"{}"),
                ("app/frontend-dist/sound/网管告警.wav", b"wav"),
            ],
        );
        let dest = root.join("out");
        let count = safe_extract(&archive, &dest).unwrap();
        assert_eq!(count, 2);
        assert_eq!(
            fs::read_to_string(dest.join("app/frontend-dist/sound/网管告警.wav")).unwrap(),
            "wav"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_link_entries_before_writing() {
        let root = std::env::temp_dir().join(format!("deploy-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("bundle.tgz");
        let file = fs::File::create(&archive).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_mtime(0);
        builder
            .append_link(&mut header, "app/link", "/etc/passwd")
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let dest = root.join("out");
        let error = safe_extract(&archive, &dest).unwrap_err();
        assert!(error.contains("链接"), "unexpected message: {error}");
        assert!(!dest.join("app/link").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_corrupted_archive() {
        let root = std::env::temp_dir().join(format!("deploy-corrupt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("bundle.tgz");
        fs::write(&archive, b"not a tarball").unwrap();
        let error = safe_extract(&archive, &root.join("out")).unwrap_err();
        assert!(
            error.contains("有效的 tar.gz"),
            "unexpected message: {error}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_parent_directory_entries() {
        let root = std::env::temp_dir().join(format!("deploy-escape-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("bundle.tgz");
        let file = fs::File::create(&archive).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        header.set_mtime(0);
        let name = b"../escape.txt";
        header.as_mut_bytes()[..name.len()].copy_from_slice(name);
        header.set_cksum();
        builder.append(&header, b"x".as_slice()).unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let dest = root.join("out");
        let error = safe_extract(&archive, &dest).unwrap_err();
        assert!(error.contains("非法路径"), "unexpected message: {error}");
        assert!(!root.join("escape.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn accepts_contiguous_files_and_skips_global_pax_headers() {
        let root = std::env::temp_dir().join(format!("deploy-pax-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("bundle.tgz");
        let file = fs::File::create(&archive).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::XGlobalHeader);
        header.set_size(0);
        header.set_mode(0o644);
        header.set_mtime(0);
        builder
            .append_data(&mut header, "pax_global_header", b"".as_slice())
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Continuous);
        header.set_size(4);
        header.set_mode(0o644);
        header.set_mtime(0);
        builder
            .append_data(&mut header, "app/stream.bin", b"data".as_slice())
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let dest = root.join("out");
        assert_eq!(safe_extract(&archive, &dest).unwrap(), 1);
        assert_eq!(
            fs::read_to_string(dest.join("app/stream.bin")).unwrap(),
            "data"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn extracted_files_and_directories_do_not_grant_group_write() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!("deploy-mode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("bundle.tgz");
        let file = fs::File::create(&archive).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_mtime(0);
        builder
            .append_data(&mut header, "app", b"".as_slice())
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o666);
        header.set_size(1);
        header.set_mtime(0);
        builder
            .append_data(&mut header, "app/config.env", b"x".as_slice())
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let dest = root.join("out");
        safe_extract(&archive, &dest).unwrap();
        let file_mode = fs::metadata(dest.join("app/config.env"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let dir_mode = fs::metadata(dest.join("app")).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o644);
        assert_eq!(dir_mode, 0o755);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removes_only_the_requested_bundle_tree() {
        let root =
            std::env::temp_dir().join(format!("deploy-desktop-bundles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let target = root.join("bundles/src-a/5");
        let sibling = root.join("bundles/src-b/9");
        fs::create_dir_all(target.join("deploy")).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        fs::write(target.join("bundle.json"), vec![0u8; 2048]).unwrap();
        fs::write(target.join("deploy/docker-compose.yml"), b"name: x").unwrap();

        let removal = remove_bundle_tree(&root, "src-a").unwrap();
        assert_eq!(removal.freed_bytes, 2048 + 7);
        assert!(!root.join("bundles/src-a").exists());
        assert!(sibling.is_dir());
        assert!(remove_bundle_tree(&root, "src-a").is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tokens_persist_in_local_file() {
        let dir =
            std::env::temp_dir().join(format!("deploy-desktop-tokens-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let id = format!("src-test-{}", std::process::id());

        secret_set(&dir, &id, "token-1").unwrap();
        assert_eq!(secret_get(&dir, &id).unwrap().as_deref(), Some("token-1"));
        assert!(secrets_file(&dir).is_file());

        secret_delete(&dir, &id).unwrap();
        let mut secrets = read_secrets(&dir).unwrap();
        secrets.insert(keychain_marker(&id), "1".to_string());
        write_secrets(&dir, &secrets).unwrap();
        assert_eq!(secret_get(&dir, &id).unwrap(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn token_library_round_trips_and_resolves_sources() {
        let root = cache_root("token-library");
        let token = ArtifactToken {
            id: "tok-1".to_string(),
            name: "云效个人令牌".to_string(),
            created_at: 1,
            updated_at: 2,
        };
        secret_set(&root, &token_secret_key(&token.id), "secret-1").unwrap();
        write_token_library(&root, &[token.clone()]).unwrap();

        let loaded = read_token_library(&root).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "云效个人令牌");
        assert_eq!(loaded[0].updated_at, 2);

        let mut source = cache_source();
        assert_eq!(source_token(&root, &source).unwrap(), None);
        source.token_id = "tok-1".to_string();
        assert_eq!(
            source_token(&root, &source).unwrap().as_deref(),
            Some("secret-1")
        );

        secret_delete(&root, &token_secret_key("tok-1")).unwrap();
        assert_eq!(source_token(&root, &source).unwrap(), None);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_token_library_is_backed_up_instead_of_overwritten() {
        let root = cache_root("corrupt-token-library");
        fs::write(token_library_path(&root), "{\"tokens\": [").unwrap();

        let error = read_token_library(&root).unwrap_err();
        assert!(error.contains("已损坏"), "unexpected message: {error}");
        assert!(!token_library_path(&root).exists());

        let backup = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.to_string_lossy().contains(".corrupt-"))
            .expect("损坏的令牌列表应保留备份");
        assert_eq!(fs::read_to_string(backup).unwrap(), "{\"tokens\": [");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_token_names_get_suffix() {
        let tokens = vec![ArtifactToken {
            id: "tok-1".to_string(),
            name: "云效".to_string(),
            ..Default::default()
        }];
        assert_eq!(unique_token_name(&tokens, "生产"), "生产");
        assert_eq!(unique_token_name(&tokens, "云效"), "云效 2");
    }

    #[cfg(unix)]
    #[test]
    fn token_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("deploy-desktop-token-perm-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        secret_set(&dir, "src-perm", "token").unwrap();
        let mode = fs::metadata(secrets_file(&dir))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        let _ = fs::remove_dir_all(&dir);
    }

    fn cache_source() -> ArtifactSource {
        ArtifactSource {
            id: "src-cache".to_string(),
            name: "缓存测试".to_string(),
            kind: "yunxiaoFlow".to_string(),
            org_id: "org".to_string(),
            pipeline_id: "pipeline".to_string(),
            artifact_name: "deploy-bundle".to_string(),
            ..Default::default()
        }
    }

    fn cache_root(label: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "deploy-desktop-{label}-{}-{stamp}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn cache_page(items: Vec<ArtifactRelease>, page: u32, has_more: bool) -> ArtifactReleasePage {
        ArtifactReleasePage {
            items,
            page,
            per_page: FLOW_RUN_PAGE_SIZE,
            has_more,
        }
    }

    #[test]
    fn cached_release_page_shows_stored_and_local_versions() {
        let root = cache_root("release-cache");
        let source = cache_source();
        store_release_cache(
            &root,
            &source,
            &cache_page(
                vec![ArtifactRelease {
                    run_id: 7,
                    version: "7".to_string(),
                    artifact_name: "deploy-bundle".to_string(),
                    built_at: 1000,
                    download_url: "https://example.aliyuncs.com/bundle?signature=secret"
                        .to_string(),
                    ..Default::default()
                }],
                1,
                true,
            ),
        );
        let local = root.join("bundles").join(&source.id).join("8");
        fs::create_dir_all(&local).unwrap();
        fs::write(
            local.join("bundle.json"),
            r#"{"metadata":{"version":"8","commit":"abcdef0123","commitShort":"abcdef0","branch":"master","builtAt":"2026-10-19T00:00:00Z"},"files":[{"path":"a","size":2048}]}"#,
        )
        .unwrap();
        let legacy = root.join("bundles").join(&source.id).join("6");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(
            legacy.join("bundle.json"),
            r#"{"schemaVersion":1,"version":"6","builtAt":"2026-10-18T00:00:00Z"}"#,
        )
        .unwrap();

        let cached = cached_release_page(&root, &source);
        assert_eq!(cached.items.len(), 2);
        assert_eq!(cached.items[0].version, "8");
        assert_eq!(cached.items[0].local_dir, local.to_string_lossy());
        assert_eq!(cached.items[0].commit_short, "abcdef0");
        assert_eq!(cached.items[0].size_bytes, 2048);
        assert_eq!(cached.items[0].built_at, 1_792_368_000_000);
        assert!(cached.items.iter().all(|item| item.version != "6"));
        assert_eq!(cached.items[1].version, "7");
        assert_eq!(cached.items[1].download_url, "");
        assert!(cached.has_more);

        let text = fs::read_to_string(release_cache_path(&root)).unwrap();
        assert!(!text.contains("signature=secret"));

        let mut changed = source.clone();
        changed.pipeline_id = "other-pipeline".to_string();
        assert!(cached_release_page(&root, &changed)
            .items
            .iter()
            .all(|item| item.version != "7"));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cached_release_page_marks_downloaded_archive_without_extraction() {
        let root = cache_root("archive-only");
        let source = cache_source();
        let archive = root.join("bundles").join(&source.id).join("9.tgz");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        fs::write(&archive, b"archive-bytes").unwrap();
        fs::write(
            archive.with_extension("meta.json"),
            r#"{"product":"demo","version":"9","commit":"abcdef0123","commitShort":"abcdef0","branch":"main","builtAt":"2026-10-19T00:00:00Z"}"#,
        )
        .unwrap();

        let cached = cached_release_page(&root, &source);
        assert_eq!(cached.items.len(), 1);
        assert_eq!(cached.items[0].version, "9");
        assert_eq!(cached.items[0].local_archive, archive.to_string_lossy());
        assert!(cached.items[0].local_dir.is_empty());
        assert_eq!(cached.items[0].commit_short, "abcdef0");
        assert_eq!(
            cached.items[0].size_bytes,
            fs::metadata(&archive).unwrap().len()
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cached_release_history_keeps_older_loaded_pages() {
        let root = cache_root("release-pages");
        let source = cache_source();
        store_release_cache(
            &root,
            &source,
            &cache_page(
                vec![ArtifactRelease {
                    run_id: 8,
                    version: "8".to_string(),
                    built_at: 2000,
                    ..Default::default()
                }],
                1,
                true,
            ),
        );
        store_release_cache(
            &root,
            &source,
            &cache_page(
                vec![ArtifactRelease {
                    run_id: 7,
                    version: "7".to_string(),
                    built_at: 1000,
                    ..Default::default()
                }],
                2,
                false,
            ),
        );

        let cached = cached_release_page(&root, &source);
        assert_eq!(
            cached
                .items
                .iter()
                .map(|item| item.version.as_str())
                .collect::<Vec<_>>(),
            vec!["8", "7"]
        );
        assert!(!cached.has_more);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn parses_bundle_build_times_with_timezone_offsets() {
        assert_eq!(
            parse_rfc3339_millis("2026-10-19T00:00:00Z"),
            Some(1_792_368_000_000)
        );
        assert_eq!(
            parse_rfc3339_millis("2026-10-19T08:00:00+08:00"),
            Some(1_792_368_000_000)
        );
        assert_eq!(parse_rfc3339_millis("not-a-time"), None);
    }
}
