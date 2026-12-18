//! 本机版本缓存：记录最近一次云端版本列表，并识别已下载的交付包。
//!
//! 缓存只用于加速首屏与断网展示；下载地址可能带临时签名，不写入本机文件。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::*;
use crate::commands::bundle::read_archive_index;

pub(super) fn cached_bundle_dir(
    config_root: &Path,
    source: &ArtifactSource,
    release: &ArtifactRelease,
) -> Option<PathBuf> {
    validate_source_id(&source.id).ok()?;
    let version = validate_artifact_version(&release.version).ok()?;
    let archive = local_archive_path(config_root, &source.id, version);
    if let Some(index) = read_archive_index(&archive) {
        if !index.sha256.is_empty()
            && index.metadata.version.trim() == version
            && archive_matches_source(source, &index.source_key)
        {
            let prepared = prepared_bundle_dir(&archive, &index.sha256);
            if bundle_has_version(&prepared, version) {
                return Some(prepared);
            }
        }
    }
    let last_dir = source.last_bundle_dir.trim();
    if !last_dir.is_empty()
        && (!archive.is_file()
            || (source.cache_scope_changed
                && cached_bundle_archive(config_root, source, release).is_none()))
    {
        let last_dir = PathBuf::from(last_dir);
        if bundle_has_version(&last_dir, version) {
            return Some(last_dir);
        }
    }
    if archive.is_file() || source.cache_scope_changed {
        return None;
    }
    let expected = bundles_dir(config_root).join(&source.id).join(version);
    bundle_has_version(&expected, version).then_some(expected)
}

pub(super) fn attach_source_cache(config_root: &Path, source: &mut ArtifactSource) {
    let mut release = ArtifactRelease {
        version: source.last_version.clone(),
        ..Default::default()
    };
    if (release.version.trim().is_empty() || release.version.trim() == "manual")
        && !source.last_bundle_dir.trim().is_empty()
    {
        if let Some(legacy) = release_from_local_bundle(source, Path::new(&source.last_bundle_dir)) {
            release.version = legacy.version;
        }
    }
    attach_local_bundle(config_root, source, &mut release);
    source.last_version = release.version;
    source.last_bundle_dir = release.local_dir;
    source.last_bundle_archive = release.local_archive;
    if validate_source_id(&source.id).is_ok() {
        let root = bundles_dir(config_root).join(&source.id);
        if root.is_dir() {
            source.local_cache_dir = root.to_string_lossy().into_owned();
        }
    }
}

pub(super) fn bundle_has_version(dir: &Path, version: &str) -> bool {
    fs::read_to_string(dir.join("bundle.json"))
        .ok()
        .and_then(|content| serde_json::from_str::<Value>(&content).ok())
        .is_some_and(|meta| {
            meta.get("metadata")
                .map(|metadata| json_str(metadata, "version").trim() == version.trim())
                .unwrap_or(false)
        })
}

/// 制品源目录下某个版本的原始交付包路径。
pub(super) fn local_archive_path(config_root: &Path, source_id: &str, version: &str) -> PathBuf {
    archive_path(
        &bundles_dir(config_root).join(source_id),
        &safe_version_key(version),
    )
}

/// 统一的制品交付包保存根目录；生产环境与离线镜像包/Docker 环境离线包放在一起，并自动迁移旧缓存。
pub(crate) fn bundles_dir(config_root: &Path) -> PathBuf {
    #[cfg(test)]
    {
        return config_root.join("bundles");
    }
    #[cfg(not(test))]
    {
        let target = crate::commands::image_library::effective_artifact_dir_at(config_root);
        migrate_legacy_bundles(&config_root.join("bundles"), &target);
        target
    }
}

#[cfg(not(test))]
fn migrate_legacy_bundles(legacy_root: &Path, target_root: &Path) {
    use std::sync::{Mutex, OnceLock};
    static MIGRATE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    let _guard = MIGRATE_LOCK.get_or_init(|| Mutex::new(())).lock();

    if legacy_root == target_root || target_root.starts_with(legacy_root) || !legacy_root.is_dir() {
        return;
    }
    migrate_dir_merge(legacy_root, target_root);
    let _ = fs::remove_dir(legacy_root);
}

#[cfg(not(test))]
fn migrate_dir_merge(src_dir: &Path, dst_dir: &Path) {
    let Ok(entries) = fs::read_dir(src_dir) else {
        return;
    };
    if fs::create_dir_all(dst_dir).is_err() {
        return;
    }
    for entry in entries.flatten() {
        let src = entry.path();
        let Ok(meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let dest = dst_dir.join(&name);
        if meta.is_dir() {
            if dest.exists() {
                if fs::symlink_metadata(&dest)
                    .map(|m| m.is_dir())
                    .unwrap_or(false)
                {
                    migrate_dir_merge(&src, &dest);
                    let _ = fs::remove_dir(&src);
                }
                continue;
            }
            if fs::rename(&src, &dest).is_ok() {
                continue;
            }
            let staging = dst_dir.join(format!(
                ".migrating-{}-{}",
                name.to_string_lossy(),
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&staging);
            if copy_recursive_no_symlinks(&src, &staging).is_ok()
                && fs::rename(&staging, &dest).is_ok()
            {
                let _ = fs::remove_dir_all(&src);
            } else {
                let _ = fs::remove_dir_all(&staging);
            }
        } else if meta.is_file() {
            if dest.exists() {
                continue;
            }
            if fs::rename(&src, &dest).is_ok() {
                continue;
            }
            let staging = dst_dir.join(format!(
                ".migrating-{}-{}",
                name.to_string_lossy(),
                std::process::id()
            ));
            let _ = fs::remove_file(&staging);
            if fs::copy(&src, &staging).is_ok() && fs::rename(&staging, &dest).is_ok() {
                let _ = fs::remove_file(&src);
            } else {
                let _ = fs::remove_file(&staging);
            }
        }
    }
}

#[cfg(not(test))]
fn copy_recursive_no_symlinks(src: &Path, dest: &Path) -> std::io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        fs::create_dir_all(dest)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            copy_recursive_no_symlinks(&entry.path(), &dest.join(entry.file_name()))?;
        }
        Ok(())
    } else if meta.is_file() {
        fs::copy(src, dest)?;
        Ok(())
    } else {
        Ok(())
    }
}

pub(super) fn cached_bundle_archive(
    config_root: &Path,
    source: &ArtifactSource,
    release: &ArtifactRelease,
) -> Option<PathBuf> {
    validate_source_id(&source.id).ok()?;
    let version = validate_artifact_version(&release.version).ok()?;
    let path = local_archive_path(config_root, &source.id, version);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let key = read_archive_index(&path).map(|index| index.source_key).unwrap_or_default();
    archive_matches_source(source, &key).then_some(path)
}

pub(super) fn archive_source_key(source: &ArtifactSource) -> String {
    let fields = [
        source.kind.as_str(),
        &source.org_id,
        &source.pipeline_id,
        &source.artifact_name,
        &source.download_url,
    ];
    let mut hasher = Sha256::new();
    for field in fields {
        hasher.update((field.len() as u64).to_le_bytes());
        hasher.update(field);
    }
    format!("{:x}", hasher.finalize())
}

fn archive_matches_source(source: &ArtifactSource, key: &str) -> bool {
    if key.is_empty() {
        return !source.cache_scope_changed;
    }
    key == archive_source_key(source)
}

pub(super) fn release_cache_path(config_root: &Path) -> PathBuf {
    config_root.join("artifact-releases-cache.json")
}

pub(super) fn release_cache(config_root: &Path) -> ReleaseCacheFile {
    fs::read_to_string(release_cache_path(config_root))
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

pub(super) fn source_signature(source: &ArtifactSource) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        source.kind, source.org_id, source.pipeline_id, source.artifact_name, source.download_url
    )
}

pub(super) fn release_cache_key(item: &ArtifactRelease) -> String {
    format!("{}|{}|{}", item.run_id, item.artifact_name, item.version)
}

/// 记录最近一次成功读取的云端版本列表，供下次打开页面或断网时先展示。
/// 下载地址可能带有临时签名，只留在当前会话，不写入本地缓存文件。
pub(super) fn store_release_cache(
    config_root: &Path,
    source: &ArtifactSource,
    page: &ArtifactReleasePage,
) {
    let mut file = release_cache(config_root);
    let signature = source_signature(source);
    let entry = file.sources.entry(source.id.clone()).or_default();
    if entry.signature != signature {
        entry.items.clear();
        entry.has_more = false;
    }
    let incoming = page.items.iter().cloned().map(|mut item| {
        item.download_url.clear();
        item.local_dir.clear();
        item.local_archive.clear();
        item
    });
    if page.page <= 1 {
        entry.items = incoming.collect();
    } else {
        for item in incoming {
            if !entry
                .items
                .iter()
                .any(|known| release_cache_key(known) == release_cache_key(&item))
            {
                entry.items.push(item);
            }
        }
    }
    entry.signature = signature;
    entry.has_more = page.has_more;
    entry.cached_at = now_millis().min(i64::MAX as u128) as i64;
    let _ = crate::core::json_store::save(
        &release_cache_path(config_root),
        &file,
        "版本缓存",
        crate::core::atomic_file::FilePermission::Default,
    );
}

pub(super) fn remove_release_cache(config_root: &Path, id: &str) {
    let mut file = release_cache(config_root);
    if file.sources.remove(id).is_none() {
        return;
    }
    let _ = crate::core::json_store::save(
        &release_cache_path(config_root),
        &file,
        "版本缓存",
        crate::core::atomic_file::FilePermission::Default,
    );
}

pub(super) fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = if month <= 2 { year - 1 } else { year };
    let era = (if year >= 0 { year } else { year - 399 }) / 400;
    let yoe = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = yoe * 365 + yoe / 4 - yoe / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

pub(super) fn parse_rfc3339_millis(text: &str) -> Option<i64> {
    let text = text.trim();
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    let hour: i64 = text.get(11..13)?.parse().ok()?;
    let minute: i64 = text.get(14..16)?.parse().ok()?;
    let second: i64 = text.get(17..19)?.parse().ok()?;
    if text.as_bytes().get(4) != Some(&b'-') || text.as_bytes().get(7) != Some(&b'-') {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let mut offset_seconds = 0i64;
    let mut rest = &text[19..];
    if let Some(fraction) = rest.strip_prefix('.') {
        rest = fraction.trim_start_matches(|character: char| character.is_ascii_digit());
    }
    if rest.starts_with('+') || rest.starts_with('-') {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let digits = rest.get(1..)?;
        let (offset_hour, offset_minute) = match digits.split_once(':') {
            Some((hour, minute)) => (hour.parse::<i64>().ok()?, minute.parse::<i64>().ok()?),
            None => (
                digits.get(0..2)?.parse::<i64>().ok()?,
                digits.get(2..4)?.parse::<i64>().ok()?,
            ),
        };
        offset_seconds = sign * (offset_hour * 3600 + offset_minute * 60);
    }
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds;
    Some(seconds * 1000)
}

pub(super) fn bundle_meta_size(meta: &Value) -> u64 {
    meta.get("files")
        .and_then(Value::as_array)
        .map(|files| files.iter().map(|item| json_u64(item, "size")).sum())
        .unwrap_or_default()
}

pub(super) fn release_from_local_bundle(
    source: &ArtifactSource,
    dir: &Path,
) -> Option<ArtifactRelease> {
    let meta: Value = fs::read_to_string(dir.join("bundle.json"))
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())?;
    // 只识别当前格式的交付包；旧格式目录不再展示，也无法直接使用。
    let metadata = meta.get("metadata")?;
    let version = validate_artifact_version(json_str(metadata, "version"))
        .ok()?
        .to_string();
    Some(ArtifactRelease {
        run_status: "cached".to_string(),
        version,
        commit: json_str(metadata, "commit").to_string(),
        commit_short: json_str(metadata, "commitShort").to_string(),
        branch: json_str(metadata, "branch").to_string(),
        built_at: parse_rfc3339_millis(json_str(metadata, "builtAt")).unwrap_or_default(),
        artifact_name: source.artifact_name.clone(),
        size_bytes: bundle_meta_size(&meta),
        local_dir: dir.to_string_lossy().to_string(),
        ..Default::default()
    })
}

pub(super) fn local_bundle_dirs(config_root: &Path, source: &ArtifactSource) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(entries) = fs::read_dir(bundles_dir(config_root).join(&source.id)) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !entry.file_name().to_string_lossy().starts_with('.') && path.is_dir() {
                dirs.push(path);
            }
        }
    }
    let last_dir = source.last_bundle_dir.trim();
    if !last_dir.is_empty() {
        let path = PathBuf::from(last_dir);
        if path.is_dir() && !dirs.iter().any(|item| item == &path) {
            dirs.push(path);
        }
    }
    dirs
}

/// 制品源目录下已下载的原始交付包。
pub(super) fn local_bundle_archives(config_root: &Path, source: &ArtifactSource) -> Vec<PathBuf> {
    let mut archives = BTreeSet::new();
    if let Ok(entries) = fs::read_dir(bundles_dir(config_root).join(&source.id)) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !name.starts_with('.') && entry.file_type().is_ok_and(|kind| kind.is_file()) {
                if name.ends_with(".tgz") {
                    archives.insert(entry.path());
                } else if let Some(version) = name.strip_suffix(".meta.json") {
                    archives.insert(entry.path().with_file_name(format!("{version}.tgz")));
                }
            }
        }
    }
    archives.into_iter().collect()
}

/// 用原包侧车元数据拼出本机版本记录，供断网时展示已下载但尚未解压的版本。
pub(super) fn release_from_local_archive(
    source: &ArtifactSource,
    archive: &Path,
) -> Option<ArtifactRelease> {
    let meta = crate::commands::bundle::cached_archive_metadata(archive)?;
    let version = validate_artifact_version(&meta.version).ok()?.to_string();
    if archive.file_stem()?.to_str()? != version {
        return None;
    }
    Some(ArtifactRelease {
        run_status: "cached".to_string(),
        version,
        commit: meta.commit,
        commit_short: meta.commit_short,
        branch: meta.branch,
        built_at: parse_rfc3339_millis(&meta.built_at).unwrap_or_default(),
        artifact_name: source.artifact_name.clone(),
        size_bytes: fs::metadata(archive).map(|meta| meta.len()).unwrap_or_default(),
        local_archive: archive.to_string_lossy().to_string(),
        ..Default::default()
    })
}

pub(super) fn cached_release_page(
    config_root: &Path,
    source: &ArtifactSource,
) -> ArtifactReleasePage {
    if source.kind == "url" {
        if let Ok(mut release) = url_release(source) {
            attach_local_bundle(config_root, source, &mut release);
            return ArtifactReleasePage {
                items: vec![release],
                page: 1,
                per_page: 1,
                has_more: false,
            };
        }
    }

    let file = release_cache(config_root);
    let mut items = Vec::new();
    let mut has_more = false;
    if let Some(entry) = file.sources.get(&source.id) {
        if entry.signature == source_signature(source) {
            items = entry.items.clone();
            has_more = entry.has_more;
        }
    }

    let local_releases = local_bundle_dirs(config_root, source)
        .into_iter()
        .filter_map(|dir| release_from_local_bundle(source, &dir))
        .chain(
            local_bundle_archives(config_root, source)
                .into_iter()
                .filter_map(|archive| release_from_local_archive(source, &archive)),
        );
    for local in local_releases {
        match items.iter_mut().find(|item| item.version == local.version) {
            Some(existing) => {
                if existing.commit.is_empty() {
                    existing.commit = local.commit;
                }
                if existing.commit_short.is_empty() {
                    existing.commit_short = local.commit_short;
                }
                if existing.branch.is_empty() {
                    existing.branch = local.branch;
                }
                if existing.built_at == 0 {
                    existing.built_at = local.built_at;
                }
                if existing.size_bytes == 0 {
                    existing.size_bytes = local.size_bytes;
                }
            }
            None => items.push(local),
        }
    }

    for item in &mut items {
        attach_local_bundle(config_root, source, item);
    }
    items.retain(|item| {
        item.run_status != "cached" || !item.local_dir.is_empty() || !item.local_archive.is_empty()
    });

    items.sort_by(|left, right| {
        right
            .built_at
            .cmp(&left.built_at)
            .then_with(|| right.run_id.cmp(&left.run_id))
    });

    ArtifactReleasePage {
        items,
        page: 1,
        per_page: FLOW_RUN_PAGE_SIZE,
        has_more,
    }
}

pub(super) fn attach_local_bundle(
    config_root: &Path,
    source: &ArtifactSource,
    release: &mut ArtifactRelease,
) {
    let archive = cached_bundle_archive(config_root, source, release);
    release.local_dir = cached_bundle_dir(config_root, source, release)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    release.local_archive = archive
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
}
