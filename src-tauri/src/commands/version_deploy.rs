//! Full-version local deployment with previous-version recovery.
//!
//! This path intentionally stops the whole Compose project before taking file and
//! data-volume snapshots. A deployment either commits the complete bundle or restores
//! the previous version; partial component updates are no longer accepted here.

use super::bundle::{
    default_components, sha256_path, write_deployed_record, ArtifactKind, ArtifactRoot, Bundle,
    DatabaseSpec, DataVolumeSpec, DeployedComposeFile, DeployedImage, DeployedRecord, ImageSpec,
    ResolvedArtifact, DEPLOYED_RECORD_DIR, DEPLOYED_RECORD_FILE,
};
use super::deployment_tx::{
    self, DeploymentLock, DeploymentTransaction, ImageSnapshot, VolumeSnapshot, PHASE_APPLYING,
    PHASE_COMMITTED, PHASE_PREPARING, PHASE_RECOVERING, PHASE_SNAPSHOTTING_DATA,
    PHASE_SNAPSHOTTING_FILES, PHASE_STARTING,
};
use crate::core::{path_guard, process};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tauri::Emitter;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDeployResult {
    pub success: bool,
    pub recovered: bool,
    pub recovery_failed: bool,
    pub stage: String,
    pub version: String,
    pub previous_version: String,
    pub project_changed: bool,
    pub project_name: String,
    pub previous_project_name: String,
    pub preserved_volumes: Vec<String>,
    pub transaction_id: String,
    pub snapshot_dir: String,
    pub error: Option<String>,
    pub output: String,
    pub duration_secs: u64,
    pub status: Option<DeploymentTransaction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentTransactionView {
    pub transaction: Option<DeploymentTransaction>,
}

struct FullDeployPlan {
    install_root: PathBuf,
    deploy_dir: PathBuf,
    bundle: Bundle,
    components: Vec<String>,
    managed_paths: Vec<String>,
    retired_paths: Vec<String>,
    new_compose: PathBuf,
    new_compose_rel: String,
    old_compose: Option<PathBuf>,
    old_compose_rel: String,
    had_deployment: bool,
    previous_version: String,
    project_name: String,
    project_changed: bool,
    previous_project_name: String,
    preserved_volumes: Vec<String>,
    incoming_config: Value,
    old_images: Vec<ImageSnapshot>,
    volumes: Vec<VolumePlan>,
    warnings: Vec<String>,
    services: Vec<String>,
    old_services: Vec<String>,
    frontend_service: String,
    frontend_port: Option<u16>,
    required_backup_bytes: u64,
    env_content: Option<String>,
    project_id: String,
}

#[derive(Debug, Clone)]
struct VolumePlan {
    logical_name: String,
    image: String,
    actual_name: String,
    exists: bool,
    bytes: u64,
    backup: bool,
}

#[tauri::command]
pub async fn deploy_local_version(
    window: tauri::Window,
    bundle_dir: String,
    install_dir: String,
    dry_run: bool,
    allow_project_switch: Option<bool>,
    expected_previous_project: Option<String>,
    backup_database: Option<bool>,
) -> Result<VersionDeployResult, String> {
    let allow_project_switch = allow_project_switch.unwrap_or(false);
    let backup_database = backup_database.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        run_full_deploy_with_options(
            Some(&window),
            &bundle_dir,
            &install_dir,
            dry_run,
            allow_project_switch,
            expected_previous_project.as_deref(),
            backup_database,
        )
    })
    .await
    .map_err(|error| format!("完整版本部署任务执行失败：{error}"))?
}

#[tauri::command]
pub async fn deploy_remote_version(
    window: tauri::Window,
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    bundle_dir: String,
    install_dir: String,
    dry_run: bool,
    allow_project_switch: Option<bool>,
    expected_previous_project: Option<String>,
    backup_database: Option<bool>,
) -> Result<VersionDeployResult, String> {
    let allow_project_switch = allow_project_switch.unwrap_or(false);
    let backup_database = backup_database.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        super::remote_update::deploy_remote_full(
            &window,
            host,
            port,
            user,
            key_path,
            bundle_dir,
            install_dir,
            dry_run,
            allow_project_switch,
            expected_previous_project.as_deref(),
            backup_database,
        )
    })
    .await
    .map_err(|error| format!("远程完整版本部署任务执行失败：{error}"))?
}

#[tauri::command]
pub async fn inspect_deployment_transaction(
    install_dir: String,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    key_path: Option<String>,
) -> Result<DeploymentTransactionView, String> {
    let remote = host
        .as_deref()
        .map(str::trim)
        .filter(|host| !host.is_empty());
    if let Some(host) = remote {
        let host = host.to_string();
        let user = user.unwrap_or_else(|| "root".to_string());
        return tauri::async_runtime::spawn_blocking(move || {
            super::remote_update::inspect_remote_transaction(
                &host,
                port.unwrap_or(22),
                &user,
                key_path.as_deref(),
                &install_dir,
            )
            .map(|transaction| DeploymentTransactionView { transaction })
        })
        .await
        .map_err(|error| format!("读取部署事务失败：{error}"))?;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let install = resolve_install_root(&install_dir, false)?;
        Ok(DeploymentTransactionView {
            transaction: if install.exists() {
                deployment_tx::latest_transaction(&install)?
            } else {
                None
            },
        })
    })
    .await
    .map_err(|error| format!("读取部署事务失败：{error}"))?
}

#[tauri::command]
pub async fn recover_deployment_transaction(
    window: tauri::Window,
    install_dir: String,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    key_path: Option<String>,
) -> Result<VersionDeployResult, String> {
    let remote = host
        .as_deref()
        .map(str::trim)
        .filter(|host| !host.is_empty());
    if let Some(host) = remote {
        let host = host.to_string();
        let user = user.unwrap_or_else(|| "root".to_string());
        return tauri::async_runtime::spawn_blocking(move || {
            super::remote_update::recover_remote_transaction(
                &window,
                &host,
                port.unwrap_or(22),
                &user,
                key_path.as_deref(),
                &install_dir,
            )
        })
        .await
        .map_err(|error| format!("恢复部署事务失败：{error}"))?;
    }
    tauri::async_runtime::spawn_blocking(move || recover_local(Some(&window), &install_dir))
        .await
        .map_err(|error| format!("恢复部署事务失败：{error}"))?
}

fn progress(
    window: Option<&tauri::Window>,
    step: &str,
    percent: usize,
    status: &str,
    message: &str,
) {
    if let Some(window) = window {
        let _ = window.emit(
            "remote-update-progress",
            super::remote_update::RemoteUpdateProgress {
                step: step.to_string(),
                percent,
                status: status.to_string(),
                message: message.to_string(),
            },
        );
    }
}

#[cfg(test)]
fn run_full_deploy(
    window: Option<&tauri::Window>,
    bundle_dir: &str,
    install_dir: &str,
    dry_run: bool,
    allow_project_switch: bool,
    expected_previous_project: Option<&str>,
) -> Result<VersionDeployResult, String> {
    run_full_deploy_with_options(
        window,
        bundle_dir,
        install_dir,
        dry_run,
        allow_project_switch,
        expected_previous_project,
        true,
    )
}

fn run_full_deploy_with_options(
    window: Option<&tauri::Window>,
    bundle_dir: &str,
    install_dir: &str,
    dry_run: bool,
    allow_project_switch: bool,
    expected_previous_project: Option<&str>,
    backup_database: bool,
) -> Result<VersionDeployResult, String> {
    let started = Instant::now();
    progress(
        window,
        "预检完整版本",
        3,
        "running",
        "核对交付包、数据卷与旧版本",
    );
    let install_root = resolve_install_root(install_dir, false)?;
    if dry_run && install_root.exists() {
        deployment_tx::ensure_no_incomplete_transaction(&install_root)?;
    }
    let _lock = if dry_run {
        None
    } else {
        if !install_root.exists() {
            fs::create_dir_all(&install_root)
                .map_err(|error| format!("无法创建部署目录 {}：{error}", install_root.display()))?;
        }
        let lock = DeploymentLock::acquire(&install_root)?;
        deployment_tx::ensure_no_incomplete_transaction(&install_root)?;
        Some(lock)
    };
    let plan = build_plan_with_options(
        bundle_dir,
        install_dir,
        allow_project_switch,
        dry_run,
        expected_previous_project,
        backup_database,
    )?;
    let _project_locks = if dry_run {
        Vec::new()
    } else {
        acquire_project_locks(&[&plan.project_name, &plan.previous_project_name])?
    };
    if !dry_run {
        validate_current_project_scope(&plan.install_root, &plan.deploy_dir, &plan.project_name)?;
    }
    if dry_run {
        let output = dry_run_output(&plan);
        progress(
            window,
            "预检通过",
            100,
            "success",
            "未停止服务，也未修改部署目录",
        );
        return Ok(result_without_transaction(
            &plan,
            true,
            false,
            PHASE_PREPARING,
            None,
            output,
            started.elapsed().as_secs(),
        ));
    }

    let mut transaction = DeploymentTransaction::new(
        &plan.install_root,
        &plan.deploy_dir,
        plan.bundle.product(),
        plan.bundle.version(),
        &plan.previous_version,
        plan.had_deployment,
        &plan.project_name,
        &plan.old_compose_rel,
        &plan.new_compose_rel,
    )?;
    transaction.previous_project_name = plan.previous_project_name.clone();
    transaction.old_images = plan.old_images.clone();
    transaction.services = plan.services.clone();
    transaction.previous_services = plan.old_services.clone();
    transaction.frontend_service = plan.frontend_service.clone();
    transaction.frontend_port = plan.frontend_port;
    transaction.set_phase(&plan.install_root, PHASE_PREPARING)?;

    let execution = execute_new_version(window, &plan, &mut transaction);
    match execution {
        Ok(mut output) => {
            if plan.project_changed {
                output.push_str(&format!(
                    "\n项目切换：{} -> {}；旧项目数据卷保留：{}。",
                    plan.previous_project_name,
                    plan.project_name,
                    if plan.preserved_volumes.is_empty() {
                        "无".to_string()
                    } else {
                        plan.preserved_volumes.join("、")
                    }
                ));
            }
            progress(
                window,
                "部署完成",
                100,
                "success",
                "完整版本已启动并通过就绪检查",
            );
            Ok(VersionDeployResult {
                success: true,
                recovered: false,
                recovery_failed: false,
                stage: PHASE_COMMITTED.to_string(),
                version: plan.bundle.version().to_string(),
                previous_version: plan.previous_version.clone(),
                project_changed: plan.project_changed,
                project_name: plan.project_name.clone(),
                previous_project_name: plan.previous_project_name.clone(),
                preserved_volumes: plan.preserved_volumes.clone(),
                transaction_id: transaction.id.clone(),
                snapshot_dir: transaction.snapshot_dir.clone(),
                error: None,
                output,
                duration_secs: started.elapsed().as_secs(),
                status: Some(transaction),
            })
        }
        Err((stage, error)) => {
            let _ = transaction.fail(&plan.install_root, &error);
            log::error!(
                target: "deploy",
                "完整版本部署失败：目录={} 阶段={stage}，详情保留在部署事务中",
                plan.install_root.display()
            );
            progress(
                window,
                "新版本失败，开始恢复",
                88,
                "running",
                "正在恢复上一版本的文件、数据卷与容器",
            );
            let recovery = recover_from_transaction(&plan.install_root, &mut transaction);
            match recovery {
                Ok(outcome) => {
                    let recovered = plan.had_deployment && outcome.started_previous;
                    let degraded = plan.had_deployment && !outcome.started_previous;
                    progress(
                        window,
                        if degraded {
                            "已恢复数据，旧版本未启动"
                        } else {
                            "已恢复上一版本"
                        },
                        100,
                        "warning",
                        if degraded {
                            "新版本部署失败，部署文件与数据库数据已恢复；上一版本未能自动启动"
                        } else {
                            "新版本部署失败，上一版本已恢复运行"
                        },
                    );
                    Ok(VersionDeployResult {
                        success: false,
                        recovered,
                        recovery_failed: false,
                        stage: stage.clone(),
                        version: plan.bundle.version().to_string(),
                        previous_version: plan.previous_version.clone(),
                        project_changed: plan.project_changed,
                        project_name: plan.project_name.clone(),
                        previous_project_name: plan.previous_project_name.clone(),
                        preserved_volumes: plan.preserved_volumes.clone(),
                        transaction_id: transaction.id.clone(),
                        snapshot_dir: transaction.snapshot_dir.clone(),
                        error: Some(error.clone()),
                        output: if degraded {
                            format!(
                                "新版本部署失败，已恢复部署文件与数据库数据，但未能自动启动上一版本\n原因：{}\n失败阶段：{stage}\n部署错误：{error}",
                                outcome.note.unwrap_or_else(|| "上一版本无法启动".to_string())
                            )
                        } else if plan.had_deployment {
                            format!(
                                "新版本部署失败，已恢复上一版本 {}\n失败阶段：{stage}\n原因：{error}",
                                if plan.previous_version.is_empty() {
                                    "未知版本"
                                } else {
                                    &plan.previous_version
                                }
                            )
                        } else {
                            format!(
                                "首次部署失败，已清理本次创建的服务与数据卷\n失败阶段：{stage}\n原因：{error}"
                            )
                        },
                        duration_secs: started.elapsed().as_secs(),
                        status: Some(transaction),
                    })
                }
                Err(recovery_error) => {
                    let _ = transaction.recovery_failed(&plan.install_root, &recovery_error);
                    progress(
                        window,
                        "自动恢复未完成",
                        100,
                        "error",
                        "部署现场已保留，请使用事务快照人工恢复",
                    );
                    Ok(VersionDeployResult {
                        success: false,
                        recovered: false,
                        recovery_failed: true,
                        stage: stage.clone(),
                        version: plan.bundle.version().to_string(),
                        previous_version: plan.previous_version.clone(),
                        project_changed: plan.project_changed,
                        project_name: plan.project_name.clone(),
                        previous_project_name: plan.previous_project_name.clone(),
                        preserved_volumes: plan.preserved_volumes.clone(),
                        transaction_id: transaction.id.clone(),
                        snapshot_dir: transaction.snapshot_dir.clone(),
                        error: Some(format!(
                            "{error}\n自动恢复失败：{recovery_error}\n快照目录：{}",
                            transaction.snapshot_dir
                        )),
                        output: format!(
                            "新版本部署失败，自动恢复未完成。现场已保留：{}\n失败阶段：{stage}\n恢复错误：{recovery_error}",
                            transaction.snapshot_dir
                        ),
                        duration_secs: started.elapsed().as_secs(),
                        status: Some(transaction),
                    })
                }
            }
        }
    }
}

fn execute_new_version(
    window: Option<&tauri::Window>,
    plan: &FullDeployPlan,
    transaction: &mut DeploymentTransaction,
) -> Result<String, (String, String)> {
    let mut output = String::new();
    transaction.deployment_started = true;
    deployment_tx::write_transaction(&plan.install_root, transaction)
        .map_err(|error| (PHASE_PREPARING.to_string(), error))?;
    if plan.had_deployment {
        progress(window, "停止旧版本", 7, "running", "停止全部应用与数据服务");
        transaction
            .set_phase(&plan.install_root, PHASE_SNAPSHOTTING_FILES)
            .map_err(|error| (PHASE_SNAPSHOTTING_FILES.to_string(), error))?;
        if let Some(old_compose) = &plan.old_compose {
            compose_checked(
                &plan.install_root,
                &plan.deploy_dir,
                old_compose,
                &["down", "--remove-orphans"],
                None,
                Duration::from_secs(600),
            )
            .map_err(|error| (PHASE_SNAPSHOTTING_FILES.to_string(), error))?;
        }
    }

    progress(
        window,
        "保存部署文件",
        14,
        "running",
        "建立可恢复的部署前文件快照",
    );
    deployment_tx::snapshot_managed_files(&plan.install_root, transaction, &plan.managed_paths)
        .map_err(|error| (PHASE_SNAPSHOTTING_FILES.to_string(), error))?;
    output.push_str(&format!(
        "文件快照：{} 项，目录 {}\n",
        transaction.files.len(),
        transaction.snapshot_dir
    ));

    let has_backup_volumes = plan.volumes.iter().any(|volume| volume.backup);
    progress(
        window,
        "备份数据卷",
        24,
        "running",
        if has_backup_volumes {
            "冷备数据库数据"
        } else {
            "已按选择跳过数据库备份"
        },
    );
    transaction
        .set_phase(&plan.install_root, PHASE_SNAPSHOTTING_DATA)
        .map_err(|error| (PHASE_SNAPSHOTTING_DATA.to_string(), error))?;
    for volume in plan.volumes.iter().filter(|volume| volume.backup) {
        if !volume.exists {
            transaction.volumes.push(VolumeSnapshot {
                logical_name: volume.logical_name.clone(),
                actual_name: volume.actual_name.clone(),
                image: volume.image.clone(),
                existed: false,
                file: String::new(),
                sha256: String::new(),
                bytes: 0,
            });
            deployment_tx::write_transaction(&plan.install_root, transaction)
                .map_err(|error| (PHASE_SNAPSHOTTING_DATA.to_string(), error))?;
            continue;
        }
        progress(
            window,
            "备份数据卷",
            25,
            "running",
            &format!("正在备份 {}", volume.logical_name),
        );
        let destination = transaction
            .snapshot_path()
            .join("volumes")
            .join(format!("{}.tar.gz", volume.logical_name));
        let (sha256, bytes) =
            deployment_tx::backup_volume_local(&volume.image, &volume.actual_name, &destination)
                .map_err(|error| (PHASE_SNAPSHOTTING_DATA.to_string(), error))?;
        transaction.volumes.push(VolumeSnapshot {
            logical_name: volume.logical_name.clone(),
            actual_name: volume.actual_name.clone(),
            image: volume.image.clone(),
            existed: true,
            file: destination.to_string_lossy().to_string(),
            sha256,
            bytes,
        });
        deployment_tx::write_transaction(&plan.install_root, transaction)
            .map_err(|error| (PHASE_SNAPSHOTTING_DATA.to_string(), error))?;
        output.push_str(&format!("数据卷 {}：{} 字节\n", volume.logical_name, bytes));
    }
    transaction
        .set_phase(&plan.install_root, PHASE_APPLYING)
        .map_err(|error| (PHASE_APPLYING.to_string(), error))?;

    progress(
        window,
        "写入完整版本",
        55,
        "running",
        "写入全部交付文件与环境变量",
    );
    let resolved_images = image_snapshots(&plan.install_root, &plan.incoming_config)
        .map_err(|error| (PHASE_APPLYING.to_string(), error))?;
    fs::create_dir_all(&plan.deploy_dir).map_err(|error| {
        (
            PHASE_APPLYING.to_string(),
            format!("创建部署目录失败：{error}"),
        )
    })?;
    for relative in &plan.retired_paths {
        remove_retired_path(&plan.install_root, relative, &mut output)
            .map_err(|error| (PHASE_APPLYING.to_string(), error))?;
    }
    for artifact in &plan
        .bundle
        .resolve_artifacts(
            &plan
                .bundle
                .select_components(&plan.components)
                .map_err(|error| (PHASE_APPLYING.to_string(), error))?,
            &plan.install_root,
            &plan.deploy_dir,
        )
        .map_err(|error| (PHASE_APPLYING.to_string(), error))?
    {
        ensure_artifact_target_replaceable(&plan.install_root, artifact)
            .map_err(|error| (PHASE_APPLYING.to_string(), error))?;
        replace_path(&artifact.source, &artifact.target)
            .map_err(|error| (PHASE_APPLYING.to_string(), error))?;
        transaction.applied_paths.push(
            deployment_tx::relative_install_path(&plan.install_root, &artifact.target)
                .map_err(|error| (PHASE_APPLYING.to_string(), error))?,
        );
        deployment_tx::write_transaction(&plan.install_root, transaction)
            .map_err(|error| (PHASE_APPLYING.to_string(), error))?;
        output.push_str(&format!("已写入：{}\n", artifact.target.to_string_lossy()));
    }
    if let Some(content) = &plan.env_content {
        super::projects::write_private_env(&plan.deploy_dir.join(".env"), content)
            .map_err(|error| (PHASE_APPLYING.to_string(), error))?;
    }
    let effective = compose_config(
        &plan.install_root,
        &plan.deploy_dir,
        &plan.new_compose,
        false,
    )
    .map_err(|error| (PHASE_APPLYING.to_string(), error))?;
    if effective.get("name").and_then(Value::as_str) != Some(plan.project_name.as_str()) {
        return Err((
            PHASE_APPLYING.to_string(),
            "新版本 Compose 项目名称与部署前不一致，已停止启动".to_string(),
        ));
    }

    progress(
        window,
        "启动新版本",
        76,
        "running",
        "启动完整服务栈并等待健康检查",
    );
    transaction
        .set_phase(&plan.install_root, PHASE_STARTING)
        .map_err(|error| (PHASE_STARTING.to_string(), error))?;
    transaction.startup_attempted = true;
    deployment_tx::write_transaction(&plan.install_root, transaction)
        .map_err(|error| (PHASE_STARTING.to_string(), error))?;
    let override_document = image_override_document(
        &plan.incoming_config,
        &resolved_images.values().cloned().collect::<Vec<_>>(),
    )
    .map_err(|error| (PHASE_STARTING.to_string(), error))?;
    compose_checked(
        &plan.install_root,
        &plan.deploy_dir,
        &plan.new_compose,
        &["up", "-d", "--remove-orphans"],
        override_document.as_deref(),
        Duration::from_secs(1800),
    )
    .map_err(|error| (PHASE_STARTING.to_string(), error))?;
    wait_for_services(
        &plan.install_root,
        &plan.deploy_dir,
        &plan.new_compose,
        &plan.services,
        frontend_probe(&plan.frontend_service, plan.frontend_port),
    )
    .map_err(|error| (PHASE_STARTING.to_string(), error))?;

    let record = deployed_record_v2(
        &plan.bundle,
        &plan.install_root,
        &plan.deploy_dir,
        &plan.project_id,
        &resolved_images,
        &plan.volumes,
        &transaction.id,
    )
    .map_err(|error| (PHASE_STARTING.to_string(), error))?;
    write_deployed_record(&plan.install_root, &record)
        .map_err(|error| (PHASE_STARTING.to_string(), error))?;
    transaction.phase = PHASE_COMMITTED.to_string();
    transaction.state = "committed".to_string();
    transaction.updated_at = chrono::Utc::now().to_rfc3339();
    deployment_tx::write_transaction(&plan.install_root, transaction)
        .map_err(|error| (PHASE_STARTING.to_string(), error))?;
    let _ = fs::remove_dir_all(transaction.snapshot_path());
    output.push_str(&format!(
        "部署成功：版本 {}，事务 {}",
        plan.bundle.version(),
        transaction.id
    ));
    Ok(output)
}

fn project_id() -> String {
    super::projects::active_project()
        .map(|project| project.id)
        .unwrap_or_default()
}

/// 项目切换会同时操作新旧两个 Compose 项目，两个项目锁都要持有到事务结束。
fn acquire_project_locks(names: &[&str]) -> Result<Vec<DeploymentLock>, String> {
    let mut unique: Vec<&str> = Vec::new();
    for name in names {
        let name = name.trim();
        if name.is_empty() || unique.contains(&name) {
            continue;
        }
        unique.push(name);
    }
    unique.sort_unstable();
    unique
        .into_iter()
        .map(DeploymentLock::acquire_project)
        .collect()
}

fn recover_local(
    window: Option<&tauri::Window>,
    install_dir: &str,
) -> Result<VersionDeployResult, String> {
    let started = Instant::now();
    let install = resolve_install_root(install_dir, true)?;
    let _lock = DeploymentLock::acquire(&install)?;
    let mut transaction = deployment_tx::incomplete_transaction(&install)?
        .ok_or_else(|| "未找到需要恢复的部署事务".to_string())?;
    let _project_locks = acquire_project_locks(&[
        &transaction.project_name,
        &transaction.previous_project_name,
    ])?;
    if !transaction.project_name.trim().is_empty() {
        validate_current_project_scope(
            &install,
            Path::new(&transaction.deploy_dir),
            &transaction.project_name,
        )?;
    }
    if !matches!(
        transaction.state.as_str(),
        "pending" | "running" | "failed" | "recovering" | "recovery_failed"
    ) {
        return Err("部署事务状态无法识别，请保留现场并人工检查".to_string());
    }
    if transaction.state == "recovered" {
        return Err("该部署事务已经恢复，请勿重复执行".to_string());
    }
    if transaction.state == "recovery_failed" {
        return Err("该部署事务上次恢复失败，请按快照目录人工处理，系统不会自动重试".to_string());
    }
    if transaction.state == "recovering" {
        return Err("该部署事务正在恢复或上次恢复被中断，请先检查事务现场后再处理".to_string());
    }
    progress(
        window,
        "恢复上一版本",
        10,
        "running",
        "停止失败版本并读取事务快照",
    );
    let recovery = recover_from_transaction(&install, &mut transaction);
    let duration_secs = started.elapsed().as_secs();
    match recovery {
        Ok(outcome) => {
            let recovered =
                transaction.had_deployment && transaction.deployment_started && outcome.started_previous;
            let degraded = transaction.had_deployment
                && transaction.deployment_started
                && !outcome.started_previous;
            Ok(VersionDeployResult {
                success: false,
                recovered,
                recovery_failed: false,
                stage: PHASE_RECOVERING.to_string(),
                version: transaction.version.clone(),
                previous_version: transaction.previous_version.clone(),
                project_changed: !transaction.previous_project_name.trim().is_empty(),
                project_name: transaction.project_name.clone(),
                previous_project_name: transaction.previous_project_name.clone(),
                preserved_volumes: Vec::new(),
                transaction_id: transaction.id.clone(),
                snapshot_dir: transaction.snapshot_dir.clone(),
                error: transaction.error.clone(),
                output: if !transaction.deployment_started {
                    format!(
                        "本次事务在修改目标前已停止，无需恢复服务、文件或数据卷\n事务：{}",
                        transaction.id
                    )
                } else if recovered {
                    format!(
                        "已恢复上一版本 {}\n事务：{}",
                        if transaction.previous_version.is_empty() {
                            "未知版本"
                        } else {
                            &transaction.previous_version
                        },
                        transaction.id
                    )
                } else if degraded {
                    format!(
                        "已恢复部署文件与数据库数据，但未能自动启动上一版本\n原因：{}\n事务：{}",
                        outcome.note.unwrap_or_else(|| "上一版本无法启动".to_string()),
                        transaction.id
                    )
                } else {
                    format!(
                        "首次部署事务已清理，未保留上一版本\n事务：{}",
                        transaction.id
                    )
                },
                duration_secs,
                status: Some(transaction),
            })
        }
        Err(error) => {
            let _ = transaction.recovery_failed(&install, &error);
            Ok(VersionDeployResult {
                success: false,
                recovered: false,
                recovery_failed: true,
                stage: PHASE_RECOVERING.to_string(),
                version: transaction.version.clone(),
                previous_version: transaction.previous_version.clone(),
                project_changed: !transaction.previous_project_name.trim().is_empty(),
                project_name: transaction.project_name.clone(),
                previous_project_name: transaction.previous_project_name.clone(),
                preserved_volumes: Vec::new(),
                transaction_id: transaction.id.clone(),
                snapshot_dir: transaction.snapshot_dir.clone(),
                error: Some(error.clone()),
                output: format!(
                    "恢复未完成，现场已保留：{}\n原因：{error}",
                    transaction.snapshot_dir
                ),
                duration_secs,
                status: Some(transaction),
            })
        }
    }
}

struct RecoveryOutcome {
    started_previous: bool,
    note: Option<String>,
}

fn recover_from_transaction(
    install: &Path,
    transaction: &mut DeploymentTransaction,
) -> Result<RecoveryOutcome, String> {
    let deploy_dir = PathBuf::from(&transaction.deploy_dir);
    let new_compose = transaction_compose_path(install, &transaction.new_compose);
    let mut previous = None;
    let mut note = None;
    if transaction.deployment_started {
        deployment_tx::verify_recovery_snapshot(transaction)?;
        if transaction.startup_attempted && !new_compose.is_file() {
            return Err(
                "失败版本的 Compose 清单缺失，无法确认服务已停止；请检查后人工恢复".to_string(),
            );
        }
        if transaction.startup_attempted {
            for volume in transaction.volumes.iter().filter(|volume| volume.existed) {
                if !super::deployment_image_bindings::valid_image_id(&volume.image) {
                    return Err(format!(
                        "数据卷 {} 的备份镜像标识无效，无法安全恢复",
                        volume.logical_name
                    ));
                }
                if inspect_image(&volume.image)?.is_none() {
                    return Err(format!(
                        "数据卷 {} 的备份镜像已不存在，无法安全恢复",
                        volume.logical_name
                    ));
                }
                deployment_tx::check_backup_tools_local(&volume.image)?;
            }
        }
        if transaction.had_deployment {
            if transaction.previous_compose.is_empty() {
                note = Some("部署事务未记录上一版本的 Compose 清单".to_string());
            } else {
                // 上一版本能否自动启动只影响“恢复后是否继续提供旧服务”。数据库与
                // 文件恢复不依赖旧镜像，因此这里失败时降级处理，不中断回滚。
                match previous_restart_plan(install, &deploy_dir, transaction) {
                    Ok(plan) => previous = Some(plan),
                    Err(reason) => {
                        log::warn!(target: "deploy", "无法自动启动上一版本：{reason}");
                        note = Some(reason);
                    }
                }
            }
        }
    }
    transaction.recover(install)?;
    if !transaction.deployment_started {
        transaction.recovered(install)?;
        return Ok(RecoveryOutcome {
            started_previous: false,
            note: None,
        });
    }
    if transaction.startup_attempted {
        compose_checked(
            install,
            &deploy_dir,
            &new_compose,
            &["down", "--remove-orphans"],
            None,
            Duration::from_secs(600),
        )
        .map_err(|error| format!("停止失败版本失败，未写入恢复内容：{error}"))?;
    }
    deployment_tx::restore_managed_files(install, transaction)?;
    for volume in transaction
        .volumes
        .iter()
        .filter(|_| transaction.startup_attempted)
    {
        if !volume.existed {
            remove_volume_if_present(&volume.actual_name, &transaction.project_name)?;
            continue;
        }
        deployment_tx::restore_volume_local(
            &volume.image,
            &volume.actual_name,
            Path::new(&volume.file),
        )?;
    }
    let started_previous = previous.is_some();
    if let Some((old_compose, old_override, old_config)) = previous {
        compose_checked(
            install,
            &deploy_dir,
            &old_compose,
            &["up", "-d", "--remove-orphans"],
            old_override.as_deref(),
            Duration::from_secs(1800),
        )?;
        let services = if transaction.previous_services.is_empty() {
            let config = compose_config(install, &deploy_dir, &old_compose, false)?;
            active_services(&config)
        } else {
            transaction.previous_services.clone()
        };
        if !services.is_empty() {
            wait_for_services(
                install,
                &deploy_dir,
                &old_compose,
                &services,
                frontend_probe(
                    &transaction.frontend_service,
                    published_frontend_port(
                        &old_config,
                        &transaction.frontend_service,
                        transaction.frontend_port,
                    ),
                ),
            )?;
        }
    }
    transaction.recovered(install)?;
    Ok(RecoveryOutcome {
        started_previous,
        note,
    })
}

fn previous_restart_plan(
    install: &Path,
    deploy_dir: &Path,
    transaction: &DeploymentTransaction,
) -> Result<(PathBuf, Option<String>, Value), String> {
    for image in &transaction.old_images {
        if !super::deployment_image_bindings::valid_image_id(&image.image_id) {
            return Err(format!(
                "上一版本部署记录中的镜像 {} 标识无效",
                image.reference
            ));
        }
        if inspect_image(&image.image_id)?.is_none() {
            return Err(format!("上一版本镜像 {} 已不存在", image.reference));
        }
    }
    let old_compose = transaction_compose_path(install, &transaction.previous_compose);
    if !old_compose.is_file() {
        return Err(format!(
            "上一版本 Compose 清单缺失：{}",
            old_compose.display()
        ));
    }
    let old_config = compose_config(install, deploy_dir, &old_compose, false)?;
    let old_override = image_override_document(&old_config, &transaction.old_images)?;
    Ok((old_compose, old_override, old_config))
}

fn remove_volume_if_present(actual_name: &str, project_name: &str) -> Result<(), String> {
    let owner = match docker_output(
        &[
            "volume",
            "inspect",
            "--format",
            "{{index .Labels \"com.docker.compose.project\"}}",
            actual_name,
        ],
        "检查待清理的数据卷",
    ) {
        Ok(output) => String::from_utf8_lossy(&output.stdout).trim().to_string(),
        Err(error) if error.to_ascii_lowercase().contains("no such volume") => return Ok(()),
        Err(error) => return Err(error),
    };
    if project_name.trim().is_empty() {
        return Err(format!(
            "数据卷 {actual_name} 缺少部署项目标识，未自动删除，请人工确认后再处理"
        ));
    }
    if !volume_owner_matches(&owner, project_name) {
        return Err(format!(
            "数据卷 {actual_name} 已不属于本次部署项目，未自动删除，请人工确认后再处理"
        ));
    }
    docker_checked(
        &["volume", "rm", actual_name],
        "清理部署前不存在的数据卷",
        Duration::from_secs(120),
    )
    .map(|_| ())
}

fn volume_owner_matches(owner: &str, project_name: &str) -> bool {
    let project_name = project_name.trim();
    !project_name.is_empty() && owner.trim() == project_name
}

pub(crate) fn image_override_document(
    config: &Value,
    images: &[ImageSnapshot],
) -> Result<Option<String>, String> {
    let Some(services) = config.get("services").and_then(Value::as_object) else {
        return Err("部署清单缺少服务，无法固定恢复镜像".to_string());
    };
    let mut overrides = BTreeMap::new();
    for (name, service) in services {
        if !active_services(config).contains(name) {
            continue;
        }
        let reference = service
            .get("image")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let image = images
            .iter()
            .find(|image| image.reference == reference)
            .filter(|image| super::deployment_image_bindings::valid_image_id(&image.image_id))
            .ok_or_else(|| format!("服务 {name} 缺少部署前核对的镜像 ID，无法安全启动"))?;
        overrides.insert(
            name,
            serde_json::json!({ "image": image.image_id, "pull_policy": "never" }),
        );
    }
    serde_json::to_string(&serde_json::json!({ "services": overrides }))
        .map(Some)
        .map_err(|error| format!("无法固定部署镜像：{error}"))
}

pub(crate) fn validate_new_deployment_isolation(
    config: &Value,
    _has_project_containers: bool,
) -> Result<(), String> {
    // 首次部署不再因为固定容器名或宿主端口而直接拒绝：端口占用已在环境检测阶段
    // 核对，容器名冲突会让 Compose 启动失败并触发自动恢复，不阻断正常部署。
    let Some(services) = config.get("services").and_then(Value::as_object) else {
        return Ok(());
    };
    for (name, service) in services {
        if service
            .get("container_name")
            .and_then(Value::as_str)
            .is_some()
        {
            log::warn!(
                target: "deploy",
                "首次部署的服务 {name} 使用固定容器名，若与已有容器冲突将在启动时失败"
            );
        }
        for mount in service
            .get("volumes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if mount.get("type").and_then(Value::as_str) == Some("volume")
                && mount.get("source").is_none()
            {
                return Err(format!(
                    "首次部署的服务 {name} 包含匿名卷，部署失败后无法可靠清理"
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_project_container_scope(
    project_name: &str,
    install: &Path,
    deploy_dir: &Path,
    raw: &str,
) -> Result<bool, String> {
    let mut found = false;
    for line in raw.lines().map(str::trim).filter(|line| !line.is_empty()) {
        found = true;
        let working_dir = line
            .split_once('|')
            .map(|(working, _)| working.trim())
            .unwrap_or(line);
        if working_dir.is_empty() {
            return Err(format!(
                "Compose 项目 {project_name} 的容器缺少工作目录标签，无法确认部署边界"
            ));
        }
        if !path_guard::path_is_within(deploy_dir, Path::new(working_dir)) {
            return Err(format!(
                "Compose 项目 {project_name} 已被其他部署目录使用（{working_dir}），已阻止部署"
            ));
        }
        if !path_guard::path_is_within(install, Path::new(working_dir)) {
            return Err(format!(
                "Compose 项目 {project_name} 的工作目录不在当前部署目录内，已阻止部署"
            ));
        }
    }
    Ok(found)
}

fn validate_current_project_scope(
    install: &Path,
    deploy_dir: &Path,
    project_name: &str,
) -> Result<(), String> {
    let raw = docker_checked(
        &[
            "ps",
            "-a",
            "--filter",
            &format!("label=com.docker.compose.project={project_name}"),
            "--format",
            "{{.Label \"com.docker.compose.project.working_dir\"}}|{{.Label \"com.docker.compose.project.config_files\"}}",
        ],
        "检查 Compose 项目容器边界",
        Duration::from_secs(60),
    )?;
    validate_project_container_scope(project_name, install, deploy_dir, &raw)?;
    Ok(())
}

pub(crate) fn published_frontend_port(
    config: &Value,
    service: &str,
    preferred: Option<u16>,
) -> Option<u16> {
    let service = config.get("services")?.get(service)?;
    let ports: Vec<u16> = service
        .get("ports")?
        .as_array()?
        .iter()
        .filter_map(|port| {
            if port
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or("tcp")
                != "tcp"
            {
                return None;
            }
            let published = port.get("published")?;
            published
                .as_str()
                .and_then(|value| value.parse().ok())
                .or_else(|| {
                    published
                        .as_u64()
                        .and_then(|value| u16::try_from(value).ok())
                })
        })
        .collect();
    preferred
        .filter(|preferred| ports.contains(preferred))
        .or_else(|| (ports.len() == 1).then(|| ports[0]))
}

fn transaction_compose_path(install: &Path, stored: &str) -> PathBuf {
    install.join(stored)
}

#[cfg(test)]
fn build_plan(
    bundle_dir: &str,
    install_dir: &str,
    allow_project_switch: bool,
    dry_run: bool,
    expected_previous_project: Option<&str>,
) -> Result<FullDeployPlan, String> {
    build_plan_with_options(
        bundle_dir,
        install_dir,
        allow_project_switch,
        dry_run,
        expected_previous_project,
        true,
    )
}

fn build_plan_with_options(
    bundle_dir: &str,
    install_dir: &str,
    allow_project_switch: bool,
    dry_run: bool,
    expected_previous_project: Option<&str>,
    backup_database: bool,
) -> Result<FullDeployPlan, String> {
    let bundle_root =
        fs::canonicalize(bundle_dir.trim()).map_err(|_| "无法访问交付包目录".to_string())?;
    let install_root = resolve_install_root(install_dir, false)?;
    if bundle_root.starts_with(&install_root) || install_root.starts_with(&bundle_root) {
        return Err("交付包与部署目录不能重叠".to_string());
    }
    let bundle = Bundle::load(&bundle_root)?;
    bundle.ensure_compatible()?;
    bundle.verify_payload()?;
    bundle.ensure_full_deploy_metadata()?;
    check_local_docker()?;

    let deploy_dir = install_root.join(bundle.deploy_source_rel());
    let components = default_components(&bundle);
    let selected = bundle.select_components(&components)?;
    let artifacts = bundle.resolve_artifacts(&selected, &install_root, &deploy_dir)?;
    if artifacts.is_empty() {
        return Err("交付包未声明可部署产物".to_string());
    }
    for artifact in &artifacts {
        if !artifact.source.exists() {
            return Err(format!("交付包缺少产物文件：{}", artifact.label));
        }
        ensure_no_symlink(&artifact.source)?;
    }
    verify_service_declarations(&bundle)?;

    let compose_source_rel = bundle.effective_compose().to_string();
    let compose_artifact = bundle
        .artifact_for_source(&compose_source_rel)
        .ok_or_else(|| "交付包未声明 Compose 清单".to_string())?;
    let compose_base = match compose_artifact.root {
        ArtifactRoot::Install => install_root.clone(),
        ArtifactRoot::Deploy => deploy_dir.clone(),
    };
    let new_compose = compose_base.join(compose_artifact.path.trim());
    let new_compose_rel = deployment_tx::relative_install_path(&install_root, &new_compose)?;
    let new_compose_source = bundle.root.join(&compose_source_rel);
    ensure_no_symlink(&new_compose_source)?;

    let record = super::bundle::read_deployed_record_strict(&install_root)?;
    if record.as_ref().is_some_and(|record| {
        record.product != bundle.product() || !matches!(record.schema_version, 1 | 2)
    }) {
        return Err("目标目录的旧部署记录与当前产品或记录版本不匹配，已停止部署".to_string());
    }
    let old_compose = find_old_compose(&install_root, &deploy_dir, record.as_ref())?;
    let (old_compose_rel, old_compose_managed) = match &old_compose {
        Some(path) => match deployment_tx::relative_install_path(&install_root, path) {
            Ok(relative) => (relative, true),
            // 手工或用其他工具启动的旧版本可能引用部署目录外的清单。该文件仍然可以
            // 用于停止旧版本和失败恢复，因此不再阻断部署，只是不纳入文件快照。
            Err(_) => (path.to_string_lossy().to_string(), false),
        },
        None => (String::new(), false),
    };
    let had_deployment = old_compose.is_some();
    let mut warnings = Vec::new();
    if let (Some(path), false) = (&old_compose, old_compose_managed) {
        let warning = format!(
            "上一版本使用的 Compose 清单位于部署目录外：{}；本次会直接使用该文件停止旧版本并在失败时恢复，请保持该文件可用",
            path.display()
        );
        log::warn!(target: "deploy", "{warning}");
        warnings.push(warning);
    }
    let previous_version = record
        .as_ref()
        .map(|item| item.version.clone())
        .unwrap_or_default();

    let env_content = super::projects::read_active_project_env()?;
    let deployment_project_id = project_id();
    let mut incoming_config =
        compose_config_bundle(&new_compose_source, &deploy_dir, env_content.as_deref())?;
    let project_name = compose_project_name(&incoming_config)
        .ok_or_else(|| "新版本 Compose 清单缺少项目名称".to_string())?;
    let project_container_scope = docker_checked(
        &[
            "ps",
            "-a",
            "--filter",
            &format!("label=com.docker.compose.project={project_name}"),
            "--format",
            "{{.Label \"com.docker.compose.project.working_dir\"}}|{{.Label \"com.docker.compose.project.config_files\"}}",
        ],
        "检查 Compose 项目容器边界",
        Duration::from_secs(60),
    )?;
    let project_containers = validate_project_container_scope(
        &project_name,
        &install_root,
        &deploy_dir,
        &project_container_scope,
    )?;
    if !had_deployment && project_containers {
        return Err(format!(
            "Compose 项目 {project_name} 已有容器，但当前目录没有可恢复的部署记录，已阻止部署"
        ));
    }
    if !had_deployment {
        validate_new_deployment_isolation(&incoming_config, false)?;
    }
    let mut project_changed = false;
    let mut previous_project_name = String::new();
    let mut preserved_volumes: Vec<String> = Vec::new();
    let current_config = if let Some(compose) = &old_compose {
        let current = compose_config(&install_root, &deploy_dir, compose, false)?;
        let current_name = compose_project_name(&current)
            .ok_or_else(|| "当前 Compose 项目名称无法解析".to_string())?;
        if allow_project_switch {
            if let Some(expected) = expected_previous_project.map(str::trim).filter(|v| !v.is_empty()) {
                if expected != current_name {
                    return Err(format!(
                        "确认切换时的旧 Compose 项目是 {expected}，但当前部署记录已是 {current_name}；目标状态在确认后发生变化，请重新核对后再部署"
                    ));
                }
            }
        }
        if current_name != project_name {
            // 停旧项目前先确认旧容器确实属于当前部署目录，避免误停其他目录的容器。
            let old_scope = docker_checked(
                &[
                    "ps",
                    "-a",
                    "--filter",
                    &format!("label=com.docker.compose.project={current_name}"),
                    "--format",
                    "{{.Label \"com.docker.compose.project.working_dir\"}}|{{.Label \"com.docker.compose.project.config_files\"}}",
                ],
                "检查上一版本 Compose 项目边界",
                Duration::from_secs(60),
            )?;
            validate_project_container_scope(
                &current_name,
                &install_root,
                &deploy_dir,
                &old_scope,
            )?;
            if project_containers {
                return Err(format!(
                    "Compose 项目 {project_name} 在本部署目录已有容器，但当前部署记录属于 {current_name}；请先清理残留容器后再切换"
                ));
            }
            if !allow_project_switch && !dry_run {
                return Err(format!(
                    "新旧版本 Compose 项目名称不同（{current_name} -> {project_name}）。切换后会使用另一组数据卷，旧项目数据不会自动迁移；请在核对页确认切换后再部署"
                ));
            }
            project_changed = true;
            previous_project_name = current_name.clone();
            preserved_volumes = declared_volume_names(&current, &current_name);
            warnings.push(if allow_project_switch {
                format!(
                    "已确认切换 Compose 项目：{current_name} -> {project_name}；旧项目数据卷保留，不会迁移到新项目，新版本使用自己的数据卷启动"
                )
            } else {
                format!(
                    "检测到 Compose 项目切换：{current_name} -> {project_name}；执行部署前需要确认，旧项目数据卷会保留但不会迁移到新项目"
                )
            });
        }
        Some(current)
    } else {
        None
    };

    let services = active_services(&incoming_config);
    let old_services = current_config
        .as_ref()
        .map(active_services)
        .unwrap_or_default();
    verify_all_declared_services(&bundle, &services)?;
    verify_declared_image_references(&bundle, &mut incoming_config)?;
    image_snapshots(&install_root, &incoming_config)?;
    let old_images = current_config
        .as_ref()
        .map(|config| {
            previous_image_snapshots(&install_root, config, record.as_ref(), &mut warnings)
        })
        .transpose()?
        .unwrap_or_default();
    let volumes = volume_plans(
        &install_root,
        &bundle,
        &incoming_config,
        current_config.as_ref(),
        project_changed,
        &preserved_volumes,
        backup_database,
        &mut warnings,
    )?;
    let mut managed_paths: BTreeSet<String> = artifacts
        .iter()
        .map(|artifact| deployment_tx::relative_install_path(&install_root, &artifact.target))
        .collect::<Result<_, _>>()?;
    let mut new_paths = managed_paths.clone();
    let mut retired_paths = BTreeSet::new();
    if let Some(record) = &record {
        for artifact in &record.artifacts {
            let relative = match artifact.root.as_str() {
                "install" => artifact.path.clone(),
                "deploy" => {
                    if bundle.deploy_source_rel().is_empty() {
                        artifact.path.clone()
                    } else {
                        format!("{}/{}", bundle.deploy_source_rel(), artifact.path)
                    }
                }
                _ => continue,
            };
            deployment_tx::validate_artifact_relative(&relative)?;
            managed_paths.insert(relative.clone());
            if !new_paths.contains(&relative) {
                retired_paths.insert(relative);
            }
        }
    }
    let env_rel = deployment_tx::relative_install_path(&install_root, &deploy_dir.join(".env"))?;
    managed_paths.insert(env_rel.clone());
    new_paths.insert(env_rel);
    let deployed_rel = format!("{DEPLOYED_RECORD_DIR}/{DEPLOYED_RECORD_FILE}");
    managed_paths.insert(deployed_rel.clone());
    new_paths.insert(deployed_rel);
    if old_compose_managed && !old_compose_rel.is_empty() {
        managed_paths.insert(old_compose_rel.clone());
        if old_compose_rel != new_compose_rel {
            retired_paths.insert(old_compose_rel.clone());
        }
    }
    managed_paths.insert(new_compose_rel.clone());
    new_paths.insert(new_compose_rel.clone());
    retired_paths.retain(|path| !new_paths.contains(path));
    // 项目切换时旧版本的数据卷会保留；旧清单路径与新清单不同时一并保留，
    // 便于需要时手动启动旧项目。路径相同时新清单会覆盖旧清单，不能声称已保留。
    if project_changed && old_compose_managed && !old_compose_rel.is_empty() {
        let volumes = if preserved_volumes.is_empty() {
            "无".to_string()
        } else {
            preserved_volumes.join("、")
        };
        if old_compose_rel == new_compose_rel {
            warnings.push(format!(
                "旧版本 Compose 清单与新清单路径相同（{old_compose_rel}），部署会覆盖该文件；如需保留旧项目的启动配置，请先复制该文件（旧数据卷：{volumes}）"
            ));
        } else {
            retired_paths.remove(&old_compose_rel);
            warnings.push(format!(
                "已保留上一版本 Compose 清单 {old_compose_rel}；需要恢复旧版本时可使用该文件启动旧项目（旧数据卷：{volumes}）"
            ));
        }
    }
    let retired_paths = minimal_retired_paths(retired_paths);
    validate_deployment_mounts(
        &bundle,
        &install_root.to_string_lossy(),
        &managed_paths,
        &incoming_config,
    )?;
    if let Some(current) = &current_config {
        validate_deployment_mounts(
            &bundle,
            &install_root.to_string_lossy(),
            &managed_paths,
            current,
        )?;
    }
    ensure_preserved_paths_untouched(&managed_paths, &bundle)?;
    ensure_preserved_paths_untouched(&retired_paths.iter().cloned().collect(), &bundle)?;

    let mut file_bytes = 0u64;
    for relative in &managed_paths {
        deployment_tx::validate_managed_relative(relative)?;
        let target = install_root.join(relative);
        for ancestor in target
            .ancestors()
            .take_while(|path| path.starts_with(&install_root))
        {
            match fs::symlink_metadata(ancestor) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err("目标受管路径包含符号链接，无法安全部署".to_string())
                }
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("无法读取目标部署路径：{error}"))
                }
                _ => {}
            }
        }
        file_bytes = file_bytes.saturating_add(tree_bytes(&target)?);
    }
    let volume_bytes = volumes
        .iter()
        .filter(|volume| volume.backup)
        .map(|volume| volume.bytes)
        .sum::<u64>();
    let incoming_bytes = artifacts
        .iter()
        .try_fold(0u64, |total, artifact| {
            tree_bytes(&artifact.source).map(|bytes| total.saturating_add(bytes))
        })?;
    let image_bytes = bundle
        .image_files()
        .iter()
        .filter_map(|path| fs::metadata(path).ok())
        .map(|metadata| metadata.len())
        .sum::<u64>();
    let required_backup_bytes = file_bytes
        .saturating_add(incoming_bytes)
        .saturating_add(volume_bytes)
        .saturating_add(image_bytes)
        .saturating_add(512 * 1024 * 1024);
    let free = available_disk_bytes(&install_root)?;
    if free < required_backup_bytes {
        return Err(format!(
            "部署分区空间不足：需要约 {:.1} GB，可用 {:.1} GB",
            required_backup_bytes as f64 / 1024.0 / 1024.0 / 1024.0,
            free as f64 / 1024.0 / 1024.0 / 1024.0
        ));
    }

    let (frontend_service, frontend_port) = frontend_declaration(&bundle);
    if let Some(current) = &current_config {
        if current
            .get("services")
            .and_then(|services| services.get(&frontend_service))
            .is_some()
            && published_frontend_port(current, &frontend_service, frontend_port).is_none()
        {
            return Err(
                "无法确定上一版本网页的 HTTP 端口，请确认旧版本的网页端口声明后再部署".to_string(),
            );
        }
    }
    Ok(FullDeployPlan {
        install_root,
        deploy_dir,
        bundle,
        components,
        managed_paths: managed_paths.into_iter().collect(),
        retired_paths,
        new_compose,
        new_compose_rel,
        old_compose,
        old_compose_rel,
        had_deployment,
        previous_version,
        project_name,
        project_changed,
        previous_project_name,
        preserved_volumes,
        incoming_config,
        old_images,
        volumes,
        warnings,
        services,
        old_services,
        frontend_service,
        frontend_port,
        required_backup_bytes,
        env_content,
        project_id: deployment_project_id,
    })
}

fn frontend_declaration(bundle: &Bundle) -> (String, Option<u16>) {
    bundle
        .descriptor
        .runtime
        .services
        .iter()
        .find(|service| service.key.eq_ignore_ascii_case("frontend"))
        .map(|service| (service.key.clone(), service.port))
        .unwrap_or_default()
}

fn dry_run_output(plan: &FullDeployPlan) -> String {
    let selected: Vec<String> = plan
        .volumes
        .iter()
        .filter(|volume| volume.backup)
        .map(|volume| format!("{}（{}）", volume.logical_name, volume.actual_name))
        .collect();
    let mut output = format!(
        "预检通过：版本 {}；部署目录 {}；{} 个服务；{}；预计备份空间约 {:.1} GB。未停止服务，也未修改目标。",
        plan.bundle.version(),
        plan.install_root.display(),
        plan.services.len(),
        if selected.is_empty() {
            "无需冷备数据库卷".to_string()
        } else {
            format!("冷备数据库卷：{}", selected.join("、"))
        },
        plan.required_backup_bytes as f64 / 1024.0 / 1024.0 / 1024.0
    );
    for warning in &plan.warnings {
        output.push_str(&format!("\n提示：{warning}。"));
    }
    if plan.project_changed {
        output.push_str(&format!(
            "\n项目切换：{} -> {}；旧项目数据卷保留：{}。",
            plan.previous_project_name,
            plan.project_name,
            if plan.preserved_volumes.is_empty() {
                "无".to_string()
            } else {
                plan.preserved_volumes.join("、")
            }
        ));
    }
    output
}

fn result_without_transaction(
    plan: &FullDeployPlan,
    success: bool,
    recovered: bool,
    stage: &str,
    error: Option<String>,
    output: String,
    duration_secs: u64,
) -> VersionDeployResult {
    VersionDeployResult {
        success,
        recovered,
        recovery_failed: false,
        stage: stage.to_string(),
        version: plan.bundle.version().to_string(),
        previous_version: plan.previous_version.clone(),
        project_changed: plan.project_changed,
        project_name: plan.project_name.clone(),
        previous_project_name: plan.previous_project_name.clone(),
        preserved_volumes: plan.preserved_volumes.clone(),
        transaction_id: String::new(),
        snapshot_dir: String::new(),
        error,
        output,
        duration_secs,
        status: None,
    }
}

fn volume_plans(
    install: &Path,
    bundle: &Bundle,
    incoming: &Value,
    current: Option<&Value>,
    project_changed: bool,
    preserved_volumes: &[String],
    backup_database: bool,
    warnings: &mut Vec<String>,
) -> Result<Vec<VolumePlan>, String> {
    let data = bundle
        .descriptor
        .runtime
        .data
        .as_ref()
        .ok_or_else(|| "交付包缺少数据卷声明".to_string())?;
    let mut result = Vec::new();
    let bindings = super::deployment_image_bindings::local_bindings(install)?;
    let mut verified_backup_images = BTreeSet::new();
    for volume in &data.volumes {
        // 只有开启数据库备份且属于数据库卷时才冷备。其余数据卷由 Docker 保留，回滚时重启上一版本即可。
        let backup = backup_database && volume_backup_required(bundle, &volume.service);
        let actual = resolved_volume_name(incoming, &volume.name, !backup)?;
        ensure_volume_mounted_by(incoming, &volume.service, &volume.name)?;
        let mut image = String::new();
        if backup {
            let reference = bundle
                .descriptor
                .images
                .iter()
                .find(|image| image.name.trim() == volume.image.trim())
                .map(|image| image.reference.clone())
                .ok_or_else(|| format!("数据卷 {} 的备份镜像未声明", volume.name))?;
            let identity = bindings
                .iter()
                .find(|binding| image_reference_matches(&binding.reference, &reference))
                .map(|binding| binding.image_id.as_str())
                .unwrap_or(&reference);
            image = inspect_local_image(identity)?
                .ok_or_else(|| format!("目标 Docker 缺少数据卷备份镜像 {reference}"))?
                .image_id;
            if verified_backup_images.insert(image.clone()) {
                if inspect_image(&image)?.is_none() {
                    return Err(format!(
                        "目标 Docker 缺少数据卷备份镜像 {image}，请先准备镜像后再部署"
                    ));
                }
                deployment_tx::check_backup_tools_local(&image)?;
            }
        }
        let exists = volume_exists(&actual)?;
        if project_changed && exists {
            warnings.push(format!(
                "数据卷 {actual} 已存在，切换后会继续使用其中的现有数据"
            ));
        }
        // 首次部署允许复用归属一致的数据卷；不存在时由本次部署直接创建。
        // 事务按部署前的真实状态记录，失败回滚只清理本次新建的卷。
        if backup && exists {
            let owner = docker_checked(
                &["volume", "inspect", "--format", "{{index .Labels \"com.docker.compose.project\"}}|{{index .Labels \"com.docker.compose.volume\"}}", &actual],
                "检查数据卷归属", Duration::from_secs(30),
            )?;
            let expected = format!(
                "{}|{}",
                compose_project_name(incoming).unwrap_or_default(),
                volume.name
            );
            if owner.trim() != expected {
                // 手工创建或由旧项目启动的卷可能缺少归属标签。卷名已与交付包声明一致，
                // 继续复用并在部署前冷备即可保证数据不丢失。
                let label = if owner.trim().is_empty() {
                    "未设置"
                } else {
                    owner.trim()
                };
                let warning = format!(
                    "数据卷 {actual} 的 Compose 归属标签为「{label}」，与当前项目「{expected}」不同；将按同名卷继续部署，并在部署前冷备"
                );
                log::warn!(target: "deploy", "{warning}");
                warnings.push(warning);
            }
        }
        if let Some(current) = current {
            if project_changed {
                if preserved_volumes.iter().any(|name| name == &actual) {
                    warnings.push(format!(
                        "数据卷 {actual} 与上一项目的实际卷同名，切换后会继续使用该卷中的现有数据"
                    ));
                }
            } else if resolved_volume_name(current, &volume.name, !backup)? != actual {
                return Err(format!(
                    "新旧版本的数据卷 {} 实际名称不一致，已停止部署",
                    volume.name
                ));
            }
        }
        let bytes = if backup && exists {
            volume_usage_bytes(&image, &actual).unwrap_or(0)
        } else {
            0
        };
        result.push(VolumePlan {
            logical_name: volume.name.clone(),
            image,
            actual_name: actual,
            exists,
            bytes,
            backup,
        });
    }
    Ok(result)
}

/// 交付包声明了数据库服务且确实有归属它的数据卷时，只冷备这些卷；
/// 无法确认数据库卷时保持原有行为，冷备全部声明的数据卷。
pub(crate) fn volume_backup_required(bundle: &Bundle, service: &str) -> bool {
    backup_service_required(
        bundle.descriptor.runtime.database.as_ref(),
        bundle
            .descriptor
            .runtime
            .data
            .as_ref()
            .map(|data| data.volumes.as_slice())
            .unwrap_or(&[]),
        service,
    )
}

fn backup_service_required(
    database: Option<&DatabaseSpec>,
    volumes: &[DataVolumeSpec],
    service: &str,
) -> bool {
    let Some(database) = database else {
        return true;
    };
    if !volumes
        .iter()
        .any(|volume| volume.service == database.service_key)
    {
        return true;
    }
    service == database.service_key
}

fn resolved_volume_name(
    config: &Value,
    logical: &str,
    allow_external: bool,
) -> Result<String, String> {
    let volume = config
        .get("volumes")
        .and_then(|value| value.get(logical))
        .and_then(Value::as_object)
        .ok_or_else(|| format!("Compose 未声明数据卷 {logical}"))?;
    let external = volume.get("external").and_then(Value::as_bool) == Some(true);
    if external && !allow_external {
        return Err(format!("数据卷 {logical} 为 external，无法安全备份与恢复"));
    }
    match volume.get("name").and_then(Value::as_str) {
        Some(name) => Ok(name.to_string()),
        // external 卷未写 name 时，Compose 直接使用逻辑名称。
        None if external => Ok(logical.to_string()),
        None => Err(format!("无法解析数据卷 {logical} 的实际名称")),
    }
}

pub(crate) fn validate_deployment_mounts(
    bundle: &Bundle,
    install: &str,
    managed: &BTreeSet<String>,
    config: &Value,
) -> Result<(), String> {
    let data = bundle
        .descriptor
        .runtime
        .data
        .as_ref()
        .ok_or_else(|| "交付包缺少持久数据声明".to_string())?;
    // 只有需要冷备的数据库卷要求命名卷、非 external、无外部存储选项。
    let backups = data
        .volumes
        .iter()
        .filter(|volume| volume_backup_required(bundle, &volume.service))
        .collect::<Vec<_>>();
    let volumes = backups
        .iter()
        .map(|volume| volume.name.clone())
        .collect::<Vec<_>>();
    let mut data_services = Vec::new();
    for volume in &backups {
        if !data_services.contains(&volume.service) {
            data_services.push(volume.service.clone());
        }
    }
    let managed = managed
        .iter()
        .map(|path| format!("{install}/{path}"))
        .collect::<Vec<_>>();
    validate_mount_contract(config, &volumes, &data_services, &managed)
}

pub(crate) fn validate_mount_contract(
    config: &Value,
    volumes: &[String],
    data_services: &[String],
    managed: &[String],
) -> Result<(), String> {
    let Some(services) = config.get("services").and_then(Value::as_object) else {
        return Err("Compose 缺少服务清单".to_string());
    };
    for (name, service) in services {
        if data_services.iter().any(|service| service == name)
            && service
                .get("volumes_from")
                .and_then(Value::as_array)
                .is_some_and(|sources| !sources.is_empty())
        {
            return Err(format!("数据库服务 {name} 使用继承数据卷，无法确认备份范围"));
        }
        for mount in service
            .get("volumes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let source = mount
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match mount
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "volume" => {
                    let backed_up = volumes.iter().any(|volume| volume == source);
                    if !backed_up {
                        if !data_services.iter().any(|service| service == name) {
                            continue;
                        }
                        return Err(format!(
                            "数据库服务 {name} 必须使用交付包声明的命名数据卷"
                        ));
                    }
                    resolved_volume_name(config, source, false)?;
                    if config
                        .pointer(&format!("/volumes/{source}/driver_opts"))
                        .and_then(Value::as_object)
                        .is_some_and(|options| !options.is_empty())
                    {
                        return Err(format!(
                            "数据卷 {source} 使用外部存储选项，本期无法自动恢复"
                        ));
                    }
                }
                "bind" => {
                    let read_only = mount
                        .get("read_only")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if read_only {
                        continue;
                    }
                    if data_services.iter().any(|service| service == name) {
                        return Err(format!(
                            "数据库服务 {name} 的宿主挂载 {source} 无法自动冷备，请改用交付包声明的数据卷"
                        ));
                    }
                    if managed.iter().any(|path| mount_path_contains(path, source)) {
                        return Err(format!(
                            "服务 {name} 的宿主挂载 {source} 指向部署受管文件，部署会覆盖其中的数据"
                        ));
                    }
                }
                "tmpfs" => {}
                _ => {}
            }
        }
    }
    Ok(())
}

fn mount_path_contains(root: &str, target: &str) -> bool {
    let normalize = |value: &str| {
        let value = path_guard::docker_path(Path::new(value))
            .to_string_lossy()
            .replace('\\', "/");
        let windows = value.as_bytes().get(1) == Some(&b':');
        let mut parts = Vec::new();
        for part in value.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part.to_string()),
            }
        }
        let normalized = parts.join("/");
        if windows {
            normalized.to_lowercase()
        } else {
            normalized
        }
    };
    let root = normalize(root);
    let target = normalize(target);
    !root.is_empty() && (root == target || target.starts_with(&format!("{root}/")))
}

fn ensure_volume_mounted_by(config: &Value, service: &str, logical: &str) -> Result<(), String> {
    let mounted = config
        .get("services")
        .and_then(|value| value.get(service))
        .and_then(|value| value.get("volumes"))
        .and_then(Value::as_array)
        .map(|volumes| {
            volumes.iter().any(|volume| {
                volume.get("type").and_then(Value::as_str) == Some("volume")
                    && volume.get("source").and_then(Value::as_str) == Some(logical)
            })
        })
        .unwrap_or(false);
    if mounted {
        Ok(())
    } else {
        Err(format!(
            "数据卷 {logical} 未挂载到声明的服务 {service}，请修正交付包"
        ))
    }
}

fn volume_usage_bytes(image: &str, actual: &str) -> Result<u64, String> {
    let mut command = crate::commands::docker_setup::docker_command();
    command
        .args(["run", "--rm", "--network", "none", "-v"])
        .arg(format!("{actual}:/data:ro"))
        .arg("--entrypoint")
        .arg("/bin/sh")
        .arg(image)
        .args(["-c", "du -sk /data 2>/dev/null | awk '{print $1}'"])
        .stdin(Stdio::null());
    let output = command
        .output()
        .map_err(|error| format!("估算数据卷大小失败：{error}"))?;
    if !output.status.success() {
        return Ok(0);
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u64>()
        .unwrap_or(0)
        .saturating_mul(1024))
}

fn deployed_record_v2(
    bundle: &Bundle,
    install: &Path,
    deploy_dir: &Path,
    project_id: &str,
    images: &BTreeMap<String, ImageSnapshot>,
    volumes: &[VolumePlan],
    transaction_id: &str,
) -> Result<DeployedRecord, String> {
    let mut record = bundle.deployed_record(project_id);
    record.schema_version = 2;
    record.images = images
        .values()
        .map(|image| DeployedImage {
            reference: image.reference.clone(),
            image_id: image.image_id.clone(),
            platform: image.platform.clone(),
        })
        .collect();
    let mut compose_files = Vec::new();
    for source in [
        bundle.descriptor.runtime.compose.trim(),
        bundle.effective_compose(),
    ] {
        if source.is_empty() {
            continue;
        }
        let Some(artifact) = bundle.artifact_for_source(source) else {
            continue;
        };
        let base = match artifact.root {
            ArtifactRoot::Install => install.to_path_buf(),
            ArtifactRoot::Deploy => deploy_dir.to_path_buf(),
        };
        let path = base.join(artifact.path.trim());
        if path.is_file() {
            compose_files.push(DeployedComposeFile {
                path: path.to_string_lossy().to_string(),
                sha256: sha256_path(&path)?,
            });
        }
    }
    record.compose_files = compose_files;
    let env = deploy_dir.join(".env");
    record.env_sha256 = if env.is_file() {
        sha256_path(&env)?
    } else {
        String::new()
    };
    record.data_volumes = volumes
        .iter()
        .map(|volume| volume.logical_name.clone())
        .collect();
    record.transaction_id = Some(transaction_id.to_string());
    Ok(record)
}

fn find_old_compose(
    install: &Path,
    deploy_dir: &Path,
    record: Option<&DeployedRecord>,
) -> Result<Option<PathBuf>, String> {
    if let Some(stored) = record
        .map(|record| record.effective_compose.as_str())
        .filter(|path| !path.is_empty())
    {
        if path_guard::has_parent_dir(Path::new(stored)) {
            return Err(
                "上一版本的生效 Compose 路径包含无效跳转，请确认旧部署配置后再部署".to_string(),
            );
        }
        let path = if path_guard::is_absolute(stored) {
            PathBuf::from(stored)
        } else {
            install.join(stored)
        };
        if !path.is_file() {
            return Err("上一版本的生效 Compose 清单缺失，请确认旧部署配置后再部署".to_string());
        }
        return Ok(Some(path));
    }
    let active = docker_checked(
        &[
            "ps",
            "-a",
            "--filter",
            &format!(
                "label=com.docker.compose.project.working_dir={}",
                path_guard::docker_path(deploy_dir).display()
            ),
            "--format",
            "{{.Label \"com.docker.compose.project.config_files\"}}",
        ],
        "检查上一版本生效清单",
        Duration::from_secs(60),
    )?;
    let stored: BTreeSet<PathBuf> = active
        .lines()
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect();
    let (mut inside, outside): (BTreeSet<PathBuf>, BTreeSet<PathBuf>) = stored.into_iter().partition(
        |path| {
            path_guard::path_is_within(deploy_dir, path)
                || path_guard::path_is_within(&install.join(".deploy-desktop"), path)
        },
    );
    if inside.len() > 1 {
        return Err(
            "上一版本合并使用多份 Compose 清单，本期无法安全恢复，请先确认生效配置".to_string(),
        );
    }
    if let Some(path) = inside.pop_first() {
        if !path.is_file() {
            return Err("上一版本的实际 Compose 清单不存在，已停止部署".to_string());
        }
        return Ok(Some(path));
    }
    // 旧版本由其他工具或手工启动时，生效清单可能位于部署目录外。只要文件仍可读取，
    // 就可以用它停止旧版本并在失败时恢复，不必强迫用户先迁移目录布局。
    let mut existing_outside: Vec<PathBuf> =
        outside.into_iter().filter(|path| path.is_file()).collect();
    match existing_outside.len() {
        0 => {}
        1 => return Ok(existing_outside.pop()),
        _ => {
            return Err(
                "上一版本使用多份部署目录外的 Compose 清单，请先确认生效配置后再部署"
                    .to_string(),
            )
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(record) = record {
        for compose in &record.compose_files {
            let path = PathBuf::from(&compose.path);
            if path.is_absolute() {
                candidates.push(path);
            } else {
                candidates.push(install.join(&path));
                candidates.push(deploy_dir.join(&path));
            }
        }
        for artifact in &record.artifacts {
            if !artifact.path.ends_with(".yml") && !artifact.path.ends_with(".yaml") {
                continue;
            }
            let base = match artifact.root.as_str() {
                "install" => install.to_path_buf(),
                "deploy" => deploy_dir.to_path_buf(),
                _ => continue,
            };
            let path = base.join(&artifact.path);
            candidates.push(path);
        }
    }
    for name in [
        "docker-compose.lan.yml",
        "docker-compose.yml",
        "docker-compose.yaml",
        "compose.yaml",
        "compose.yml",
    ] {
        candidates.push(deploy_dir.join(name));
    }
    candidates.sort();
    candidates.dedup();
    let existing: Vec<_> = candidates
        .into_iter()
        .filter(|path| path.is_file())
        .collect();
    if existing.len() > 1 {
        return Err(
            "旧部署未记录实际生效的 Compose，且存在多份清单；请先确认旧版本的生效清单".to_string(),
        );
    }
    let selected = existing.into_iter().next();
    if selected.is_none() && record.is_some() {
        return Err("旧部署记录存在，但找不到上一版本 Compose 清单，已停止部署".to_string());
    }
    Ok(selected)
}

fn ensure_no_symlink(path: &Path) -> Result<(), String> {
    let metadata = fs::symlink_metadata(path).map_err(|_| "无法读取交付包文件".to_string())?;
    if metadata.file_type().is_symlink() {
        return Err("交付包包含符号链接，无法安全部署".to_string());
    }
    Ok(())
}

fn verify_service_declarations(bundle: &Bundle) -> Result<(), String> {
    let source = bundle.effective_compose();
    let path = bundle.root.join(source);
    let content = fs::read_to_string(&path)
        .map_err(|_| format!("无法读取交付包中的 Compose 清单 {source}"))?;
    let services: BTreeSet<String> = crate::core::compose::service_names(&content)
        .map_err(|_| "交付包 Compose 清单格式错误".to_string())?
        .into_iter()
        .collect();
    let missing: Vec<&str> = bundle
        .descriptor
        .runtime
        .services
        .iter()
        .map(|service| service.key.as_str())
        .filter(|key| !services.contains(*key))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "交付包声明的服务未出现在 Compose 清单：{}",
            missing.join("、")
        ))
    }
}

fn verify_all_declared_services(bundle: &Bundle, actual: &[String]) -> Result<(), String> {
    let undeclared: Vec<_> = actual
        .iter()
        .filter(|key| {
            !bundle
                .descriptor
                .runtime
                .services
                .iter()
                .any(|service| service.key == **key)
        })
        .collect();
    if !undeclared.is_empty() {
        return Err(format!(
            "Compose 包含未声明角色的服务：{}",
            undeclared
                .iter()
                .map(|key| key.as_str())
                .collect::<Vec<_>>()
                .join("、")
        ));
    }
    let missing: Vec<&str> = bundle
        .descriptor
        .runtime
        .services
        .iter()
        .map(|service| service.key.as_str())
        .filter(|key| !actual.iter().any(|item| item == key))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "交付包服务未出现在实际 Compose 配置：{}",
            missing.join("、")
        ))
    }
}

pub(crate) fn verify_declared_image_references(
    bundle: &Bundle,
    config: &mut Value,
) -> Result<(), String> {
    pin_declared_image_references(&bundle.descriptor.images, config)
}

/// 交付包清单里的镜像通常带 `@sha256:` 摘要，Compose 的 `image:` 行可以只用
/// 仓库与标签；打包脚本按去摘要后的引用比较。这里同样只比较仓库与标签，
/// 命中后把内存配置收敛到清单里的摘要引用，供后续镜像检查和启动覆盖使用。
fn digest_parts(reference: &str) -> Option<(&str, &str)> {
    let (base, digest) = reference.rsplit_once("@sha256:")?;
    if digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some((base, digest))
    } else {
        None
    }
}

fn sha256_base(reference: &str) -> Option<&str> {
    digest_parts(reference).map(|(base, _)| base)
}

/// 上一版本记录保存的是摘要引用，磁盘上的 Compose 可能只写标签或写成另一个
/// 摘要；只要仓库与标签一致就视为同一个镜像，优先使用记录里的镜像标识。
pub(crate) fn image_reference_matches(recorded: &str, configured: &str) -> bool {
    image_reference_key(recorded) == image_reference_key(configured)
}

fn image_reference_key(reference: &str) -> &str {
    let value = reference.trim();
    sha256_base(value).unwrap_or(value)
}

fn declared_image<'a>(images: &'a [ImageSpec], reference: &str) -> Option<&'a ImageSpec> {
    let reference = reference.trim();
    images
        .iter()
        .find(|image| image.reference.trim() == reference)
        .or_else(|| {
            let key = image_reference_key(reference);
            images
                .iter()
                .find(|image| image_reference_key(&image.reference) == key)
        })
}

/// 校验 Compose 的镜像引用，并把只用标签的引用收敛到清单里的摘要引用。
/// 后续镜像检查与启动覆盖都以摘要为准，避免标签在本地漂移后绕过校验。
fn pin_declared_image_references(
    images: &[ImageSpec],
    config: &mut Value,
) -> Result<(), String> {
    let Some(services) = config.get_mut("services").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    for service in services.values_mut() {
        let active = service
            .get("profiles")
            .and_then(Value::as_array)
            .map(|profiles| profiles.is_empty())
            .unwrap_or(true);
        if !active {
            continue;
        }
        let reference = service
            .get("image")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let declared = declared_image(images, &reference).ok_or_else(|| {
            format!("Compose 服务镜像 {reference} 未在交付包镜像清单中声明，请重新构建制品")
        })?;
        // 清单未带摘要时不反向覆盖 Compose 已写明的摘要，避免把固定引用降级为标签。
        let target = if digest_parts(&declared.reference).is_some() {
            declared.reference.clone()
        } else {
            reference.clone()
        };
        if target != reference {
            service["image"] = Value::String(target);
        }
    }
    Ok(())
}

fn compose_project_name(config: &Value) -> Option<String> {
    config
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Compose 配置解析后的实际卷名：显式 `name` 优先，否则按项目名补前缀。
pub(crate) fn declared_volume_names(config: &Value, project_name: &str) -> Vec<String> {
    config
        .get("volumes")
        .and_then(Value::as_object)
        .map(|volumes| {
            volumes
                .iter()
                .map(|(logical, volume)| {
                    let external = volume.get("external").and_then(Value::as_bool) == Some(true);
                    volume
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            if external {
                                logical.clone()
                            } else {
                                format!("{project_name}_{logical}")
                            }
                        })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn active_service_configs(config: &Value) -> Vec<&Value> {
    config
        .get("services")
        .and_then(Value::as_object)
        .map(|services| {
            services
                .values()
                .filter(|service| {
                    service
                        .get("profiles")
                        .and_then(Value::as_array)
                        .map(|profiles| profiles.is_empty())
                        .unwrap_or(true)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn active_services(config: &Value) -> Vec<String> {
    config
        .get("services")
        .and_then(Value::as_object)
        .map(|services| {
            services
                .iter()
                .filter(|(_, service)| {
                    service
                        .get("profiles")
                        .and_then(Value::as_array)
                        .map(|profiles| profiles.is_empty())
                        .unwrap_or(true)
                })
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

fn image_snapshots(
    install: &Path,
    config: &Value,
) -> Result<BTreeMap<String, ImageSnapshot>, String> {
    let bindings = super::deployment_image_bindings::local_bindings(install)?;
    let mut result = BTreeMap::new();
    for service in active_service_configs(config) {
        let reference = service
            .get("image")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "Compose 服务未声明镜像".to_string())?;
        let identity = bindings
            .iter()
            .find(|binding| image_reference_matches(&binding.reference, reference))
            .map(|binding| binding.image_id.as_str())
            .unwrap_or(reference);
        let snapshot = inspect_local_image(identity)?
            .ok_or_else(|| format!("目标 Docker 缺少镜像 {reference}，请先准备完整版本镜像"))?;
        result.insert(reference.to_string(), snapshot);
    }
    Ok(result)
}

fn previous_image_snapshots(
    install: &Path,
    config: &Value,
    record: Option<&DeployedRecord>,
    warnings: &mut Vec<String>,
) -> Result<Vec<ImageSnapshot>, String> {
    let recorded = record
        .map(|record| record.images.as_slice())
        .unwrap_or_default();
    let bindings = super::deployment_image_bindings::local_bindings(install)?;
    let mut result = BTreeMap::new();
    for service in active_service_configs(config) {
        let reference = service
            .get("image")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| "上一版本服务未声明镜像".to_string())?;
        if result.contains_key(reference) {
            continue;
        }
        let recorded_image = recorded
            .iter()
            .find(|image| image_reference_matches(&image.reference, reference));
        let inspected = match recorded_image {
            Some(image) if super::deployment_image_bindings::valid_image_id(&image.image_id) => {
                inspect_image(&image.image_id)?
            }
            Some(_) => None,
            None => {
                let identity = bindings
                    .iter()
                    .find(|binding| binding.reference == reference)
                    .map(|binding| binding.image_id.as_str())
                    .unwrap_or(reference);
                inspect_image(identity)?
            }
        };
        match inspected {
            Some(inspected) => {
                result.insert(
                    reference.to_string(),
                    ImageSnapshot {
                        reference: reference.to_string(),
                        image_id: inspected.image_id,
                        platform: inspected.platform,
                    },
                );
            }
            // 旧镜像被清理不应阻止新版本部署。数据卷仍在部署前冷备，失败时先恢复
            // 数据库数据，只是无法再自动启动上一版本的容器。
            None => {
                let warning = format!(
                    "上一版本镜像 {reference} 已不存在，本次仍会继续部署；如果部署失败，会恢复数据库数据但无法自动启动上一版本"
                );
                log::warn!(target: "deploy", "{warning}");
                warnings.push(warning);
            }
        }
    }
    Ok(result.into_values().collect())
}

/// 只有 Docker 明确返回“卷不存在”时才视为不存在，其他检查失败按错误处理，
/// 避免瞬时故障把已有数据卷误记为部署前不存在，回滚时误删。
fn volume_exists(name: &str) -> Result<bool, String> {
    let mut command = crate::commands::docker_setup::docker_command();
    command.args(["volume", "inspect", "--", name]);
    let output = process::run(
        command,
        process::Input::Bytes(vec![]),
        process::Options {
            timeout: Duration::from_secs(30),
            ..process::Options::default()
        },
    )?;
    if output.status.success() {
        return Ok(true);
    }
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    if stderr.contains("no such volume") {
        Ok(false)
    } else {
        Err(format!("无法确认数据卷 {name} 是否存在：{}", stderr.trim()))
    }
}

fn image_lookup_candidates(reference: &str) -> Vec<&str> {
    match sha256_base(reference) {
        Some(base) if !base.trim().is_empty() => vec![reference, base],
        _ => vec![reference],
    }
}

/// 查找本机镜像：先按清单里的摘要引用，再回退到仓库与标签。
///
/// 从离线包导入或本地构建的镜像可能没有记录 RepoDigest，按 `仓库:标签@sha256:` 检查
/// 会失败，但镜像本身仍然可用；此时按仓库与标签命中，并使用其真实镜像 ID。
fn inspect_local_image(reference: &str) -> Result<Option<ImageSnapshot>, String> {
    for candidate in image_lookup_candidates(reference) {
        if let Some(mut snapshot) = inspect_image(candidate)? {
            if candidate != reference {
                log::warn!(
                    target: "deploy",
                    "镜像 {reference} 未以摘要引用存在，按仓库与标签使用本机镜像 {candidate}"
                );
            }
            snapshot.reference = reference.to_string();
            return Ok(Some(snapshot));
        }
    }
    Ok(None)
}

/// 供其他部署入口复用：只判断本机能否使用该镜像，摘要不可用时按标签回退。
pub(crate) fn local_image_exists(reference: &str) -> Result<bool, String> {
    Ok(inspect_local_image(reference)?.is_some())
}

fn inspect_image(reference: &str) -> Result<Option<ImageSnapshot>, String> {
    let output = docker_output(
        &[
            "image",
            "inspect",
            "--format",
            "{{.Id}}|{{.Os}}/{{.Architecture}}",
            "--",
            reference,
        ],
        &format!("检查镜像 {reference}"),
    );
    let output = match output {
        Ok(output) => output,
        Err(_) => return Ok(None),
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let (id, platform) = text
        .trim()
        .split_once('|')
        .ok_or_else(|| format!("镜像 {reference} 状态无法解析"))?;
    Ok(Some(ImageSnapshot {
        reference: reference.to_string(),
        image_id: id.to_string(),
        platform: platform.to_string(),
    }))
}

fn compose_config_bundle(
    compose: &Path,
    deploy_dir: &Path,
    env_content: Option<&str>,
) -> Result<Value, String> {
    let mut command = crate::commands::docker_setup::docker_command();
    command
        .arg("compose")
        .arg("--project-directory")
        .arg(path_guard::docker_path(deploy_dir));
    let env_files = super::docker_ops::resolve_env_files_for(
        deploy_dir.parent().unwrap_or(deploy_dir),
        deploy_dir,
    );
    for env in env_files
        .iter()
        .filter(|env| env.file_name().and_then(|name| name.to_str()) != Some(".env.local"))
    {
        command.arg("--env-file").arg(path_guard::docker_path(&env));
    }
    let _env = if let Some(content) = env_content {
        let path = std::env::temp_dir().join(format!(
            "deploy-preflight-{}.env",
            crate::core::backup::unique_suffix()
        ));
        super::projects::write_private_env(&path, content)?;
        command
            .arg("--env-file")
            .arg(path_guard::docker_path(&path));
        Some(TemporaryEnvFile(path))
    } else {
        None
    };
    for env in env_files
        .iter()
        .filter(|env| env.file_name().and_then(|name| name.to_str()) == Some(".env.local"))
    {
        command.arg("--env-file").arg(path_guard::docker_path(&env));
    }
    command.arg("-f").arg(path_guard::docker_path(compose));
    run_compose_json(command)
}

fn compose_config(
    install: &Path,
    deploy_dir: &Path,
    compose: &Path,
    override_document: bool,
) -> Result<Value, String> {
    let mut command = compose_base_command(install, deploy_dir, compose);
    if override_document {
        if let Some(document) =
            super::deployment_image_bindings::local_override_document(install, compose, false)?
        {
            command.args(["-f", "-"]);
            return run_compose_json_with_input(command, document.into_bytes());
        }
    }
    run_compose_json(command)
}

fn run_compose_json(mut command: Command) -> Result<Value, String> {
    command.args(["config", "--format", "json"]);
    let output = process::run(
        command,
        process::Input::Bytes(vec![]),
        process::Options::default(),
    )?;
    if !output.status.success() {
        return Err(compose_error(
            "读取 Compose 配置",
            &String::from_utf8_lossy(&output.stderr),
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| "无法解析 Compose 配置，请检查 Docker Compose 版本".to_string())
}

fn run_compose_json_with_input(mut command: Command, input: Vec<u8>) -> Result<Value, String> {
    command.args(["config", "--format", "json"]);
    let output = process::run(
        command,
        process::Input::Bytes(input),
        process::Options::default(),
    )?;
    if !output.status.success() {
        return Err(compose_error(
            "读取 Compose 配置",
            &String::from_utf8_lossy(&output.stderr),
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| "无法解析 Compose 配置，请检查 Docker Compose 版本".to_string())
}

fn compose_base_command(install: &Path, deploy_dir: &Path, compose: &Path) -> Command {
    let mut command = crate::commands::docker_setup::docker_command();
    command
        .arg("compose")
        .arg("--project-directory")
        .arg(path_guard::docker_path(deploy_dir));
    for env in super::docker_ops::resolve_env_files_for(install, deploy_dir) {
        command.arg("--env-file").arg(path_guard::docker_path(&env));
    }
    command
        .arg("-f")
        .arg(path_guard::docker_path(compose))
        .current_dir(path_guard::docker_path(deploy_dir));
    command
}

fn compose_checked(
    install: &Path,
    deploy_dir: &Path,
    compose: &Path,
    action: &[&str],
    override_document: Option<&str>,
    timeout: Duration,
) -> Result<String, String> {
    let mut command = compose_base_command(install, deploy_dir, compose);
    let input = if let Some(document) = override_document {
        command.args(["-f", "-"]);
        document.as_bytes().to_vec()
    } else {
        Vec::new()
    };
    command.args(action);
    let output = process::run(
        command,
        process::Input::Bytes(input),
        process::Options {
            timeout,
            ..process::Options::default()
        },
    )?;
    if output.status.success() {
        Ok(format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    } else {
        Err(compose_error(
            "Compose 操作",
            &String::from_utf8_lossy(&output.stderr),
        ))
    }
}

fn compose_error(action: &str, stderr: &str) -> String {
    let detail = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join("；");
    if detail.is_empty() {
        format!("{action}失败，请检查 Docker 与 Compose 状态")
    } else {
        format!("{action}失败：{detail}")
    }
}

fn wait_for_services(
    install: &Path,
    deploy_dir: &Path,
    compose: &Path,
    services: &[String],
    frontend: Option<(&str, u16)>,
) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        let mut unready = Vec::new();
        let mut stopped = Vec::new();
        for service in services {
            let ids = compose_checked(
                install,
                deploy_dir,
                compose,
                &["ps", "-a", "-q", service],
                None,
                Duration::from_secs(60),
            )
            .unwrap_or_default();
            if ids.trim().is_empty() {
                unready.push(service.clone());
                continue;
            }
            for id in ids.lines().map(str::trim).filter(|id| !id.is_empty()) {
                let output = docker_output(
                    &[
                        "inspect",
                        "--format",
                        "{{.State.Status}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}",
                        id,
                    ],
                    "检查容器状态",
                )?;
                let state = String::from_utf8_lossy(&output.stdout);
                let (status, health) = state.trim().split_once('|').unwrap_or(("missing", "none"));
                if matches!(status, "exited" | "dead") {
                    stopped.push(service.clone());
                    unready.push(service.clone());
                } else if status != "running" || matches!(health, "unhealthy" | "starting") {
                    unready.push(service.clone());
                }
            }
        }
        if !stopped.is_empty() {
            return Err(format!(
                "服务 {} 的容器已退出，无法通过就绪检查{}",
                stopped.join("、"),
                service_logs(install, deploy_dir, compose, &stopped)
            ));
        }
        let http_unready =
            unready.is_empty() && frontend.map(|(_, port)| !http_ready(port)).unwrap_or(false);
        if unready.is_empty() && !http_unready {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let detail = service_logs(install, deploy_dir, compose, &unready);
            if http_unready {
                let (service, port) = frontend.ok_or_else(|| "网页服务端口未声明".to_string())?;
                return Err(format!(
                    "网页服务 {service} 未通过 HTTP 就绪检查：127.0.0.1:{port}{detail}"
                ));
            }
            return Err(format!(
                "服务未在等待时间内就绪：{}{}",
                unready.join("、"),
                detail
            ));
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

fn service_logs(
    install: &Path,
    deploy_dir: &Path,
    compose: &Path,
    services: &[String],
) -> String {
    let mut detail = String::new();
    for service in services.iter().take(3) {
        let logs = compose_checked(
            install,
            deploy_dir,
            compose,
            &["logs", "--tail", "30", service],
            None,
            Duration::from_secs(60),
        )
        .unwrap_or_default();
        detail.push_str(&format!("\n{service}: {logs}"));
    }
    detail
}

fn frontend_probe(service: &str, port: Option<u16>) -> Option<(&str, u16)> {
    if service.trim().is_empty() {
        return None;
    }
    port.map(|port| (service, port))
}

fn http_ready(port: u16) -> bool {
    let Some(mut stream) = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(3),
    )
    .ok() else {
        return false;
    };
    use std::io::{Read, Write};
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let request = b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
    if stream.write_all(request).is_err() {
        return false;
    }
    let mut response = [0u8; 64];
    let Ok(read) = stream.read(&mut response) else {
        return false;
    };
    let status = String::from_utf8_lossy(&response[..read]);
    status
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .map(|code| (200..400).contains(&code))
        .unwrap_or(false)
}

fn docker_output(args: &[&str], purpose: &str) -> Result<std::process::Output, String> {
    let mut command = crate::commands::docker_setup::docker_command();
    command.args(args);
    let output = process::run(
        command,
        process::Input::Bytes(vec![]),
        process::Options {
            timeout: Duration::from_secs(600),
            ..process::Options::default()
        },
    )?;
    if output.status.success() {
        Ok(output)
    } else {
        Err(format!(
            "{purpose}失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn docker_checked(args: &[&str], purpose: &str, timeout: Duration) -> Result<String, String> {
    let mut command = crate::commands::docker_setup::docker_command();
    command.args(args);
    let output = process::run(
        command,
        process::Input::Bytes(vec![]),
        process::Options {
            timeout,
            ..process::Options::default()
        },
    )?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        Err(format!(
            "{purpose}失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn check_local_docker() -> Result<(), String> {
    let context = docker_checked(
        &[
            "context",
            "inspect",
            "--format",
            "{{.Endpoints.docker.Host}}",
        ],
        "读取 Docker 连接",
        Duration::from_secs(30),
    )?;
    let endpoint = std::env::var("DOCKER_CONTEXT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|_| context.clone())
        .or_else(|| std::env::var("DOCKER_HOST").ok())
        .unwrap_or(context);
    if !endpoint.trim().starts_with("unix://") && !endpoint.trim().starts_with("npipe://") {
        return Err("完整版本部署仅支持本机 Docker，请切换本机 Docker 连接".to_string());
    }
    docker_checked(
        &["info", "--format", "{{.ServerVersion}}"],
        "检查 Docker",
        Duration::from_secs(30),
    )?;
    docker_checked(
        &["compose", "version"],
        "检查 Docker Compose",
        Duration::from_secs(30),
    )?;
    Ok(())
}

struct TemporaryEnvFile(PathBuf);

impl Drop for TemporaryEnvFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub(crate) fn resolve_install_root(raw: &str, must_exist: bool) -> Result<PathBuf, String> {
    let path = Path::new(raw.trim());
    if !path.is_absolute() || path_guard::has_parent_dir(path) {
        return Err("部署目录必须使用不含上级跳转的绝对路径".to_string());
    }
    if path.exists() {
        let canonical =
            fs::canonicalize(path).map_err(|_| "部署目录不存在或无法访问".to_string())?;
        if !canonical.is_dir() || canonical.parent().is_none() {
            return Err("部署目录无效，请选择具体目录".to_string());
        }
        for part in canonical.ancestors() {
            if fs::symlink_metadata(part)
                .map(|meta| meta.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err("部署路径含符号链接，请选择实际目录".to_string());
            }
        }
        return Ok(canonical);
    }
    if must_exist {
        return Err("部署目录不存在".to_string());
    }
    let parent = path.parent().ok_or_else(|| "部署目录无效".to_string())?;
    let canonical_parent =
        fs::canonicalize(parent).map_err(|_| "部署目录的上级目录不存在".to_string())?;
    if canonical_parent.parent().is_none() {
        return Err("部署目录不能是系统根目录".to_string());
    }
    Ok(canonical_parent.join(path.file_name().ok_or_else(|| "部署目录无效".to_string())?))
}

fn replace_path(source: &Path, target: &Path) -> Result<(), String> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("创建部署目录 {} 失败：{error}", parent.display()))?;
    }
    remove_target(target)?;
    if source.is_dir() {
        copy_dir(source, target)
    } else {
        deployment_tx::retry_file_operation(|| fs::copy(source, target))
            .map(|_| ())
            .map_err(|error| format!("写入部署文件 {} 失败：{error}", target.display()))
    }
}

/// 执行层再次核对目标类型，避免绕过核对步骤删除非空目录或用户文件。
fn ensure_artifact_target_replaceable(
    install_root: &Path,
    artifact: &ResolvedArtifact,
) -> Result<(), String> {
    ensure_no_symlink_ancestors(install_root, &artifact.target).map_err(|_| {
        format!(
            "制品 {} 的目标路径包含符号链接或无法访问，请先处理目标目录后重新部署",
            artifact.label
        )
    })?;
    let metadata = match fs::symlink_metadata(&artifact.target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "无法读取制品 {} 的目标路径：{error}",
                artifact.label
            ));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "制品 {} 的目标是符号链接，请先处理目标路径后重新部署",
            artifact.label
        ));
    }
    match artifact.kind {
        ArtifactKind::File if metadata.is_dir() => {
            if !empty_directory(&artifact.target)? {
                return Err(format!(
                    "制品 {} 的目标是非空目录，请先处理该目录后重新部署",
                    artifact.label
                ));
            }
        }
        ArtifactKind::Dir if !metadata.is_dir() => {
            return Err(format!(
                "制品 {} 的目标不是目录，请先处理该路径后重新部署",
                artifact.label
            ));
        }
        _ => {}
    }
    Ok(())
}

fn ensure_no_symlink_ancestors(install_root: &Path, target: &Path) -> Result<(), String> {
    let relative = target
        .strip_prefix(install_root)
        .map_err(|_| "部署路径超出部署目录".to_string())?;
    let mut current = install_root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        if current == target {
            break;
        }
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err("部署路径包含符号链接".to_string());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(format!("无法读取部署路径：{error}")),
        }
    }
    Ok(())
}

fn remove_retired_path(
    install_root: &Path,
    relative: &str,
    output: &mut String,
) -> Result<(), String> {
    let target = install_root.join(relative);
    ensure_no_symlink_ancestors(install_root, &target)?;
    let metadata = match fs::symlink_metadata(&target) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("无法读取待清理路径 {}：{error}", target.display())),
    };
    if metadata.file_type().is_symlink() {
        output.push_str(&format!("保留旧路径（符号链接）：{}\n", target.display()));
        return Ok(());
    }
    if metadata.is_dir() && !empty_directory(&target)? {
        output.push_str(&format!("保留非空旧目录：{}\n", target.display()));
        return Ok(());
    }
    deployment_tx::remove_deployment_path(&target)
}

fn empty_directory(path: &Path) -> Result<bool, String> {
    let mut entries = fs::read_dir(path)
        .map_err(|error| format!("无法读取目标目录 {}：{error}", path.display()))?;
    match entries.next() {
        None => Ok(true),
        Some(Ok(_)) => Ok(false),
        Some(Err(error)) => Err(format!("无法读取目标目录 {}：{error}", path.display())),
    }
}

fn copy_dir(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target)
        .map_err(|error| format!("创建部署目录 {} 失败：{error}", target.display()))?;
    for entry in fs::read_dir(source)
        .map_err(|error| format!("读取交付目录 {} 失败：{error}", source.display()))?
    {
        let entry = entry.map_err(|error| format!("读取交付文件失败：{error}"))?;
        let destination = target.join(entry.file_name());
        if entry
            .file_type()
            .map_err(|error| format!("读取交付文件类型失败：{error}"))?
            .is_dir()
        {
            copy_dir(&entry.path(), &destination)?;
        } else {
            deployment_tx::retry_file_operation(|| fs::copy(entry.path(), &destination))
                .map_err(|error| format!("写入部署文件失败：{error}"))?;
        }
    }
    Ok(())
}

fn remove_target(path: &Path) -> Result<(), String> {
    deployment_tx::remove_deployment_path(path)
}

fn tree_bytes(path: &Path) -> Result<u64, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("无法读取待快照路径：{error}")),
    };
    if metadata.file_type().is_symlink() {
        return Err("目标受管目录包含符号链接，无法安全部署".to_string());
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    let mut total = 0u64;
    for entry in fs::read_dir(path).map_err(|error| format!("无法读取待快照目录：{error}"))?
    {
        let entry = entry.map_err(|error| format!("无法读取待快照文件：{error}"))?;
        total = total.saturating_add(tree_bytes(&entry.path())?);
    }
    Ok(total)
}

fn minimal_retired_paths(paths: BTreeSet<String>) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for path in paths {
        let covered = result
            .iter()
            .any(|parent| path == *parent || path.starts_with(&format!("{parent}/")));
        if !covered {
            result.push(path);
        }
    }
    result
}

fn ensure_preserved_paths_untouched(
    paths: &BTreeSet<String>,
    bundle: &Bundle,
) -> Result<(), String> {
    let preserved = bundle
        .descriptor
        .runtime
        .data
        .as_ref()
        .map(|data| data.paths.iter().map(|path| path.path.trim()))
        .into_iter()
        .flatten()
        .filter(|path| !path.is_empty());
    for preserve in preserved {
        for path in paths {
            if path == preserve
                || path.starts_with(&format!("{preserve}/"))
                || preserve.starts_with(&format!("{path}/"))
            {
                return Err(format!(
                    "部署受管路径 {path} 与保留数据目录 {preserve} 重叠，已阻止部署以保护现有数据"
                ));
            }
        }
    }
    Ok(())
}

fn available_disk_bytes(path: &Path) -> Result<u64, String> {
    crate::core::disk::available_bytes(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previous_compose_uses_recorded_variant_instead_of_filename_order() {
        let install = std::env::temp_dir().join(format!(
            "previous-compose-{}",
            crate::core::backup::unique_suffix()
        ));
        let deploy = install.join("deploy");
        fs::create_dir_all(&deploy).unwrap();
        fs::write(deploy.join("app.yml"), "services: {}").unwrap();
        fs::write(deploy.join("z-variant.yml"), "services: {}").unwrap();
        let mut record: DeployedRecord = serde_json::from_value(serde_json::json!({
            "schemaVersion": 2, "projectId": "demo", "product": "demo", "version": "1",
            "installedAt": "", "artifacts": [],
            "effectiveCompose": "deploy/z-variant.yml"
        }))
        .unwrap();
        assert_eq!(
            find_old_compose(&install, &deploy, Some(&record)).unwrap(),
            Some(deploy.join("z-variant.yml"))
        );
        record.effective_compose = "stack/old-compose.yml".to_string();
        assert!(find_old_compose(&install, &deploy, Some(&record)).is_err());
        // 旧清单位于部署目录外但文件仍在时继续可用，不再要求先迁移目录布局。
        fs::create_dir_all(install.join("stack")).unwrap();
        fs::write(install.join("stack/old-compose.yml"), "services: {}").unwrap();
        assert_eq!(
            find_old_compose(&install, &deploy, Some(&record)).unwrap(),
            Some(install.join("stack/old-compose.yml"))
        );
        record.effective_compose = "../escape.yml".to_string();
        assert!(find_old_compose(&install, &deploy, Some(&record)).is_err());
        fs::remove_dir_all(install).unwrap();
    }

    #[test]
    fn frontend_ports_prefer_declared_http_port_and_reject_ambiguity() {
        let config = serde_json::json!({"services": {"frontend": {"ports": [
            {"published": "9090", "target": 9090, "protocol": "tcp"},
            {"published": "8080", "target": 80, "protocol": "tcp"}
        ]}}});
        assert_eq!(
            published_frontend_port(&config, "frontend", Some(8080)),
            Some(8080)
        );
        assert_eq!(
            published_frontend_port(&config, "frontend", Some(18080)),
            None
        );
    }

    #[test]
    fn persistent_mount_contract_matches_shared_cases() {
        let fixture: Value =
            serde_json::from_str(include_str!("../../../fixtures/deployment/mounts.json")).unwrap();
        let contract = &fixture["contract"];
        let strings = |key: &str| {
            contract[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        for case in fixture["cases"].as_array().unwrap() {
            let result = validate_mount_contract(
                &case["config"],
                &strings("volumes"),
                &strings("dataServices"),
                &strings("managed"),
            );
            assert_eq!(
                result.is_ok(),
                case["valid"].as_bool().unwrap(),
                "{}: {:?}",
                case["name"],
                result
            );
        }
    }

    #[test]
    fn image_overrides_use_frozen_previous_image_ids() {
        let reference = format!("demo/api@sha256:{}", "a".repeat(64));
        let old_id = format!("sha256:{}", "b".repeat(64));
        let config = serde_json::json!({"services": {"api": {"image": reference}}});
        let images = [ImageSnapshot {
            reference,
            image_id: old_id.clone(),
            platform: "linux/amd64".to_string(),
        }];
        let document = image_override_document(&config, &images).unwrap().unwrap();
        let parsed: Value = serde_json::from_str(&document).unwrap();
        assert_eq!(parsed["services"]["api"]["image"], old_id);
        assert_eq!(parsed["services"]["api"]["pull_policy"], "never");
        assert!(image_override_document(&config, &[]).is_err());
    }

    #[test]
    fn install_root_rejects_traversal_and_roots() {
        for path in ["", "/", "relative", "/tmp/../escape"] {
            assert!(resolve_install_root(path, false).is_err(), "{path}");
        }
    }

    #[test]
    fn active_services_skip_profiles() {
        let config = serde_json::json!({
            "services": {
                "api": {"image": "demo/api:1"},
                "tools": {"image": "demo/tools:1", "profiles": ["debug"]}
            }
        });
        assert_eq!(active_services(&config), vec!["api".to_string()]);
    }

    #[test]
    fn first_deploy_can_resolve_a_missing_install_directory() {
        let parent = std::env::temp_dir().join(format!(
            "version-deploy-parent-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&parent).unwrap();
        let target = parent.join("app");
        let resolved = resolve_install_root(&target.to_string_lossy(), false).unwrap();
        assert_eq!(
            resolved.file_name().and_then(|name| name.to_str()),
            Some("app")
        );
        assert!(resolve_install_root(&target.to_string_lossy(), true).is_err());
        let _ = fs::remove_dir_all(parent);
    }

    #[test]
    fn backup_volumes_reject_external_and_other_volumes_allow_it() {
        let config = serde_json::json!({
            "volumes": {
                "db-data": {"name": "demo_db-data"},
                "shared": {"name": "shared", "external": true}
            }
        });
        assert_eq!(
            resolved_volume_name(&config, "db-data", false).unwrap(),
            "demo_db-data"
        );
        assert_eq!(
            resolved_volume_name(&config, "shared", true).unwrap(),
            "shared"
        );
        assert!(resolved_volume_name(&config, "shared", false)
            .unwrap_err()
            .contains("external"));
    }

    #[test]
    fn only_database_volumes_require_backup() {
        let volumes = vec![
            DataVolumeSpec {
                name: "db-data".to_string(),
                service: "postgres".to_string(),
                image: "busybox".to_string(),
                required: true,
            },
            DataVolumeSpec {
                name: "kafka-data".to_string(),
                service: "kafka".to_string(),
                image: "busybox".to_string(),
                required: true,
            },
        ];
        let database = DatabaseSpec {
            service_key: "postgres".to_string(),
            name: "demo".to_string(),
            client: "psql".to_string(),
            port: 5432,
        };
        assert!(backup_service_required(Some(&database), &volumes, "postgres"));
        assert!(!backup_service_required(Some(&database), &volumes, "kafka"));
        assert!(backup_service_required(None, &volumes, "kafka"));
        let without_database_volume = vec![volumes[1].clone()];
        assert!(backup_service_required(
            Some(&database),
            &without_database_volume,
            "kafka"
        ));
    }

    #[test]
    fn frontend_probe_requires_a_declared_port() {
        assert_eq!(
            frontend_probe("frontend", Some(18080)),
            Some(("frontend", 18080))
        );
        assert_eq!(frontend_probe("frontend", None), None);
        assert_eq!(frontend_probe("", Some(18080)), None);
    }

    #[test]
    fn journal_compose_paths_resolve_from_the_install_root() {
        let path = transaction_compose_path(Path::new("/srv/app"), "deploy/docker-compose.yml");
        assert_eq!(path, Path::new("/srv/app/deploy/docker-compose.yml"));
    }

    #[test]
    fn retired_paths_collapse_nested_entries() {
        let paths = [
            "config".to_string(),
            "config/old.yml".to_string(),
            "site/old".to_string(),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            minimal_retired_paths(paths),
            vec!["config".to_string(), "site/old".to_string()]
        );
    }

    #[test]
    fn compose_project_containers_must_belong_to_the_current_deploy_directory() {
        let install = Path::new("/srv/app");
        let deploy = Path::new("/srv/app/deploy");
        assert_eq!(
            validate_project_container_scope(
                "demo",
                install,
                deploy,
                "/srv/app/deploy|/srv/app/deploy/docker-compose.yml\n"
            )
            .unwrap(),
            true
        );
        assert!(validate_project_container_scope(
            "demo",
            install,
            deploy,
            "/srv/other/deploy|/srv/other/deploy/docker-compose.yml\n"
        )
        .unwrap_err()
        .contains("其他部署目录"));
        assert!(validate_project_container_scope("demo", install, deploy, "|\n")
            .unwrap_err()
            .contains("工作目录标签"));
    }

    #[test]
    fn compose_tags_are_pinned_to_declared_digest_references() {
        let pinned = format!(
            "bellsoft/liberica-openjdk-rocky:21-cds@sha256:{}",
            "a".repeat(64)
        );
        let images = [ImageSpec {
            name: "jdk".to_string(),
            reference: pinned.clone(),
            role: super::super::bundle::ImageRole::Base,
            required: true,
            bundle_file: String::new(),
        }];
        let mut tagged = serde_json::json!({
            "services": { "api": { "image": "bellsoft/liberica-openjdk-rocky:21-cds" } }
        });
        assert!(pin_declared_image_references(&images, &mut tagged).is_ok());
        assert_eq!(
            tagged["services"]["api"]["image"].as_str(),
            Some(pinned.as_str())
        );
        let mut pinned_config = serde_json::json!({
            "services": { "api": { "image": pinned.clone() } }
        });
        assert!(pin_declared_image_references(&images, &mut pinned_config).is_ok());
        let mut undeclared = serde_json::json!({
            "services": { "api": { "image": "nginx:1.27-alpine" } }
        });
        assert!(pin_declared_image_references(&images, &mut undeclared).is_err());
        let mut mismatched_digest = serde_json::json!({
            "services": { "api": { "image": format!("bellsoft/liberica-openjdk-rocky:21-cds@sha256:{}", "b".repeat(64)) } }
        });
        assert!(pin_declared_image_references(&images, &mut mismatched_digest).is_ok());
        assert_eq!(
            mismatched_digest["services"]["api"]["image"].as_str(),
            Some(pinned.as_str())
        );
        let mut wrong_case = serde_json::json!({
            "services": { "api": { "image": "Bellsoft/liberica-openjdk-rocky:21-cds" } }
        });
        assert!(pin_declared_image_references(&images, &mut wrong_case).is_err());
        let ambiguous = [
            images[0].clone(),
            ImageSpec {
                name: "jdk-other".to_string(),
                reference: format!(
                    "bellsoft/liberica-openjdk-rocky:21-cds@sha256:{}",
                    "c".repeat(64)
                ),
                role: super::super::bundle::ImageRole::Base,
                required: true,
                bundle_file: String::new(),
            },
        ];
        let mut ambiguous_config = serde_json::json!({
            "services": { "api": { "image": "bellsoft/liberica-openjdk-rocky:21-cds" } }
        });
        assert!(pin_declared_image_references(&ambiguous, &mut ambiguous_config).is_ok());
        assert_eq!(
            ambiguous_config["services"]["api"]["image"].as_str(),
            Some(pinned.as_str())
        );
    }

    #[test]
    fn recorded_digest_references_match_compose_tags_only() {
        let pinned = format!("demo/api:latest@sha256:{}", "a".repeat(64));
        assert!(image_reference_matches(&pinned, "demo/api:latest"));
        assert!(image_reference_matches(&pinned, &pinned));
        assert!(!image_reference_matches(&pinned, "demo/api:v2"));
        assert!(image_reference_matches(
            &pinned,
            &format!("demo/api:latest@sha256:{}", "b".repeat(64))
        ));
    }

    #[test]
    fn image_lookup_tries_digest_before_repository_and_tag() {
        let pinned = format!("demo/api:latest@sha256:{}", "a".repeat(64));
        assert_eq!(
            image_lookup_candidates(&pinned),
            vec![pinned.as_str(), "demo/api:latest"]
        );
        assert_eq!(
            image_lookup_candidates("demo/api:latest"),
            vec!["demo/api:latest"]
        );
        assert_eq!(
            image_lookup_candidates("demo/api:latest@sha256:short"),
            vec!["demo/api:latest@sha256:short"]
        );
    }

    #[test]
    fn artifact_write_replaces_an_empty_placeholder_directory() {
        let root = std::env::temp_dir().join(format!(
            "version-deploy-placeholder-{}",
            crate::core::backup::unique_suffix()
        ));
        let source = root.join("staged/server.jar");
        let install = root.join("install");
        let target = install.join("backend-java/server/target/server.jar");
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(&source, b"jar").unwrap();
        let artifact = ResolvedArtifact {
            key: "server-jar".to_string(),
            label: "后端程序".to_string(),
            source: source.clone(),
            target: target.clone(),
            kind: ArtifactKind::File,
        };

        ensure_artifact_target_replaceable(&install, &artifact).unwrap();
        replace_path(&source, &target).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"jar");
        assert!(target.is_file());

        fs::remove_file(&target).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("user.txt"), b"user").unwrap();
        let error = ensure_artifact_target_replaceable(&install, &artifact).unwrap_err();
        assert!(error.contains("非空目录"), "{error}");
        assert_eq!(fs::read(target.join("user.txt")).unwrap(), b"user");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn volume_owner_check_rejects_a_recreated_volume() {
        assert!(volume_owner_matches("demo", "demo"));
        assert!(volume_owner_matches(" demo ", " demo "));
        assert!(!volume_owner_matches("other", "demo"));
        assert!(!volume_owner_matches("demo", ""));
        assert!(!volume_owner_matches("", "demo"));
    }

    #[test]
    fn declared_volume_names_add_project_prefix_only_without_explicit_name() {
        let config = serde_json::json!({
            "volumes": {
                "db": {},
                "shared": { "name": "shared-data" },
                "ext": { "external": true }
            }
        });
        let names = declared_volume_names(&config, "demo");
        assert!(names.contains(&"demo_db".to_string()));
        assert!(names.contains(&"shared-data".to_string()));
        assert!(names.contains(&"ext".to_string()));
    }

    #[test]
    fn retired_non_empty_directories_are_preserved() {
        let root = std::env::temp_dir().join(format!(
            "version-deploy-retired-{}",
            crate::core::backup::unique_suffix()
        ));
        let install = root.join("install");
        fs::create_dir_all(install.join("old-dir")).unwrap();
        fs::write(install.join("old-dir/user.txt"), b"user").unwrap();
        let mut output = String::new();

        remove_retired_path(&install, "old-dir", &mut output).unwrap();

        assert_eq!(
            fs::read(install.join("old-dir/user.txt")).unwrap(),
            b"user"
        );
        assert!(output.contains("保留非空旧目录"));
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn artifact_targets_reject_symlinked_ancestors() {
        let root = std::env::temp_dir().join(format!(
            "version-deploy-link-{}",
            crate::core::backup::unique_suffix()
        ));
        let install = root.join("install");
        let outside = root.join("outside");
        fs::create_dir_all(&install).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, install.join("linked")).unwrap();
        let artifact = ResolvedArtifact {
            key: "server-jar".to_string(),
            label: "后端程序".to_string(),
            source: root.join("staged/server.jar"),
            target: install.join("linked/server.jar"),
            kind: ArtifactKind::File,
        };

        let error = ensure_artifact_target_replaceable(&install, &artifact).unwrap_err();
        assert!(error.contains("符号链接"), "{error}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    #[ignore = "需要本机 Docker；运行 cargo test local_full_deploy_smoke -- --ignored --nocapture"]
    fn local_full_deploy_smoke() {
        let docker_ready = Command::new("docker")
            .arg("info")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        assert!(docker_ready, "本机 Docker 不可用，无法执行部署冒烟测试");

        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                % 1_000_000
        );
        let root = std::env::temp_dir().join(format!("deploy-smoke-{suffix}"));
        let install = root.join("install");
        let project = format!("deploy-smoke-{suffix}");
        let port = {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.local_addr().unwrap().port()
        };
        fs::create_dir_all(&root).unwrap();
        let cleanup = SmokeCleanup {
            project: project.clone(),
            compose: install.join("deploy/docker-compose.yml"),
            root: root.clone(),
        };

        let v1 = write_smoke_bundle(&root.join("bundle-v1"), &project, port, "version-one", false);
        let v2 = write_smoke_bundle(&root.join("bundle-v2"), &project, port, "version-two", false);
        let v3 = write_smoke_bundle(&root.join("bundle-v3"), &project, port, "version-three", true);

        let first = run_full_deploy(
            None,
            v1.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            false,
            None,
        )
        .expect("首次部署应成功");
        assert!(first.success, "{:?}", first);
        assert!(
            !first.output.contains("数据卷 cache-data"),
            "非数据库卷不应冷备：{}",
            first.output
        );

        wait_for_smoke_postgres(&project, &cleanup.compose);
        let created = compose_exec(
            &project,
            &cleanup.compose,
            "db",
            &[
                "psql",
                "-U",
                "postgres",
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                "CREATE TABLE smoke(value text); INSERT INTO smoke VALUES ('kept');",
            ],
        );
        assert!(created.0, "写入数据库失败：{}", created.2);
        let cached = compose_exec(
            &project,
            &cleanup.compose,
            "cache",
            &["sh", "-c", "echo kept > /cache/marker.txt"],
        );
        assert!(cached.0, "写入缓存卷失败：{}", cached.2);

        let second = run_full_deploy(
            None,
            v2.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            false,
            None,
        )
        .expect("升级部署应成功");
        assert!(second.success, "{:?}", second);
        assert!(
            second.output.contains("数据卷 db-data"),
            "升级时应冷备数据库卷：{}",
            second.output
        );
        assert!(
            !second.output.contains("数据卷 cache-data"),
            "非数据库卷不应进入恢复：{}",
            second.output
        );

        let value = compose_exec(
            &project,
            &cleanup.compose,
            "db",
            &["psql", "-U", "postgres", "-tAc", "SELECT value FROM smoke"],
        );
        assert!(value.0, "读取数据库失败：{}", value.2);
        assert_eq!(value.1.trim(), "kept", "数据库数据在升级后应保留");
        let marker = compose_exec(
            &project,
            &cleanup.compose,
            "cache",
            &["cat", "/cache/marker.txt"],
        );
        assert!(marker.0, "读取缓存卷失败：{}", marker.2);
        assert_eq!(marker.1.trim(), "kept", "非数据库卷在升级后应保留");
        assert_eq!(
            fs::read_to_string(install.join("data/version.txt")).unwrap(),
            "version-two"
        );
        let page = Command::new("curl")
            .args(["-fsS", &format!("http://127.0.0.1:{port}/")])
            .output()
            .expect("执行 curl");
        assert!(
            page.status.success() && String::from_utf8_lossy(&page.stdout).contains("version-two"),
            "网页制品未更新：{}",
            String::from_utf8_lossy(&page.stdout)
        );

        let inserted = compose_exec(
            &project,
            &cleanup.compose,
            "db",
            &[
                "psql",
                "-U",
                "postgres",
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                "INSERT INTO smoke VALUES ('before-rollback');",
            ],
        );
        assert!(inserted.0, "写入回滚前数据失败：{}", inserted.2);
        let failed = run_full_deploy(
            None,
            v3.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            false,
            None,
        )
        .expect("失败部署应返回恢复结果");
        assert!(!failed.success, "新版本应启动失败：{failed:?}");
        assert!(failed.recovered, "新版本失败后应自动恢复：{failed:?}");
        let rows = compose_exec(
            &project,
            &cleanup.compose,
            "db",
            &[
                "psql",
                "-U",
                "postgres",
                "-tAc",
                "SELECT string_agg(value, ',' ORDER BY value) FROM smoke",
            ],
        );
        assert!(rows.0, "回滚后读取数据库失败：{}", rows.2);
        assert_eq!(
            rows.1.trim(),
            "before-rollback,kept",
            "回滚后数据库数据应完整保留"
        );
        assert_eq!(
            fs::read_to_string(install.join("data/version.txt")).unwrap(),
            "version-two",
            "回滚后应恢复上一版本文件"
        );
        let restored_page = Command::new("curl")
            .args(["-fsS", &format!("http://127.0.0.1:{port}/")])
            .output()
            .expect("执行 curl");
        assert!(
            restored_page.status.success()
                && String::from_utf8_lossy(&restored_page.stdout).contains("version-two"),
            "回滚后网页应恢复上一版本：{}",
            String::from_utf8_lossy(&restored_page.stdout)
        );
        let marker = compose_exec(
            &project,
            &cleanup.compose,
            "cache",
            &["cat", "/cache/marker.txt"],
        );
        assert!(marker.0, "回滚后读取缓存卷失败：{}", marker.2);
        assert_eq!(marker.1.trim(), "kept", "回滚不应清理非数据库卷");
    }

    #[test]
    #[ignore = "诊断真实交付包：设置 DEPLOY_REAL_BUNDLE 与 DEPLOY_REAL_INSTALL"]
    fn real_bundle_preflight() {
        let bundle = std::env::var("DEPLOY_REAL_BUNDLE").expect("缺少 DEPLOY_REAL_BUNDLE");
        let install = std::env::var("DEPLOY_REAL_INSTALL").expect("缺少 DEPLOY_REAL_INSTALL");
        match build_plan(&bundle, &install, false, true, None) {
            Ok(plan) => println!(
                "预检通过：版本={} 服务={} 卷={} 备份空间={} 字节",
                plan.bundle.version(),
                plan.services.len(),
                plan.volumes.len(),
                plan.required_backup_bytes
            ),
            Err(error) => panic!("预检失败：{error}"),
        }
    }

    #[test]
    #[ignore = "需要本机 Docker；运行 cargo test local_full_deploy_project_switch_smoke -- --ignored --nocapture"]
    fn local_full_deploy_project_switch_smoke() {
        let docker_ready = Command::new("docker")
            .arg("info")
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        assert!(docker_ready, "本机 Docker 不可用，无法执行项目切换冒烟测试");

        let suffix = format!(
            "{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                % 1_000_000
        );
        let root = std::env::temp_dir().join(format!("deploy-switch-{suffix}"));
        let install = root.join("install");
        let project_a = format!("deploy-switch-a-{suffix}");
        let project_b = format!("deploy-switch-b-{suffix}");
        let port = {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.local_addr().unwrap().port()
        };
        fs::create_dir_all(&root).unwrap();
        let _cleanup = SwitchSmokeCleanup {
            projects: vec![project_a.clone(), project_b.clone()],
            root: root.clone(),
        };
        let compose = install.join("deploy/docker-compose.yml");
        let a = write_smoke_bundle(&root.join("bundle-a"), &project_a, port, "version-a", false);
        let b = write_smoke_bundle(&root.join("bundle-b"), &project_b, port, "version-b", false);

        let first = run_full_deploy(
            None,
            a.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            false,
            None,
        )
        .expect("旧项目首次部署应成功");
        assert!(first.success, "{first:?}");
        assert!(!first.project_changed);

        wait_for_smoke_postgres(&project_a, &compose);
        let created = compose_exec(
            &project_a,
            &compose,
            "db",
            &[
                "psql",
                "-U",
                "postgres",
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                "CREATE TABLE smoke(value text); INSERT INTO smoke VALUES ('kept');",
            ],
        );
        assert!(created.0, "写入旧项目数据失败：{}", created.2);

        let blocked = run_full_deploy(
            None,
            b.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            false,
            None,
        )
        .expect_err("未确认的项目切换必须被阻止");
        assert!(
            blocked.contains("新旧版本 Compose 项目名称不同") && blocked.contains("确认"),
            "{blocked}"
        );

        let drifted = run_full_deploy(
            None,
            b.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            true,
            Some("some-other-project"),
        )
        .expect_err("确认后旧项目变化必须被阻止");
        assert!(drifted.contains("确认切换时"), "{drifted}");

        let switched = run_full_deploy(
            None,
            b.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            true,
            Some(&project_a),
        )
        .expect("确认后项目切换应成功");
        assert!(switched.success, "{switched:?}");
        assert!(switched.project_changed);
        assert_eq!(switched.previous_project_name, project_a);
        assert_eq!(switched.project_name, project_b);
        assert!(switched.output.contains("项目切换"), "{}", switched.output);

        let old_containers = Command::new("docker")
            .args([
                "ps",
                "-aq",
                "--filter",
                &format!("label=com.docker.compose.project={project_a}"),
            ])
            .output()
            .expect("检查旧项目容器");
        assert!(
            String::from_utf8_lossy(&old_containers.stdout)
                .trim()
                .is_empty(),
            "旧项目容器应已停止并移除"
        );
        for volume in [format!("{project_a}-db"), format!("{project_a}-cache")] {
            assert!(
                Command::new("docker")
                    .args(["volume", "inspect", &volume])
                    .output()
                    .expect("检查旧数据卷")
                    .status
                    .success(),
                "旧数据卷 {volume} 应保留"
            );
        }

        wait_for_smoke_postgres(&project_b, &compose);
        let relation = compose_exec(
            &project_b,
            &compose,
            "db",
            &["psql", "-U", "postgres", "-tAc", "SELECT to_regclass('public.smoke')"],
        );
        assert!(relation.0, "读取新项目数据库失败：{}", relation.2);
        assert!(
            relation.1.trim().is_empty(),
            "新项目应使用新的空数据库，而不是旧项目数据"
        );

        let switched_back = run_full_deploy(
            None,
            a.to_string_lossy().as_ref(),
            install.to_string_lossy().as_ref(),
            false,
            true,
            Some(&project_b),
        )
        .expect("切回旧项目应成功");
        assert!(switched_back.success, "{switched_back:?}");
        wait_for_smoke_postgres(&project_a, &compose);
        let rows = compose_exec(
            &project_a,
            &compose,
            "db",
            &["psql", "-U", "postgres", "-tAc", "SELECT count(*) FROM smoke"],
        );
        assert!(rows.0, "读取切回后的数据库失败：{}", rows.2);
        assert_eq!(rows.1.trim(), "1", "切回旧项目应继续使用原数据卷");
    }

    struct SwitchSmokeCleanup {
        projects: Vec<String>,
        root: PathBuf,
    }

    impl Drop for SwitchSmokeCleanup {
        fn drop(&mut self) {
            for project in &self.projects {
                let containers = Command::new("docker")
                    .args([
                        "ps",
                        "-aq",
                        "--filter",
                        &format!("label=com.docker.compose.project={project}"),
                    ])
                    .output();
                if let Ok(output) = containers {
                    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
                    let ids: Vec<&str> = stdout.split_whitespace().collect();
                    if !ids.is_empty() {
                        let _ = Command::new("docker").arg("rm").arg("-f").args(ids).output();
                    }
                }
                for suffix in ["db", "cache"] {
                    let _ = Command::new("docker")
                        .args(["volume", "rm", "-f", &format!("{project}-{suffix}")])
                        .output();
                }
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    struct SmokeCleanup {
        project: String,
        compose: PathBuf,
        root: PathBuf,
    }

    impl Drop for SmokeCleanup {
        fn drop(&mut self) {
            if self.compose.is_file() {
                let _ = Command::new("docker")
                    .args(["compose", "-p", &self.project, "-f"])
                    .arg(&self.compose)
                    .args(["down", "-v", "--remove-orphans"])
                    .output();
            }
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn compose_exec(
        project: &str,
        compose: &Path,
        service: &str,
        command: &[&str],
    ) -> (bool, String, String) {
        let output = Command::new("docker")
            .args(["compose", "-p", project, "-f"])
            .arg(compose)
            .args(["exec", "-T", service])
            .args(command)
            .output()
            .expect("执行 docker compose exec");
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).to_string(),
            String::from_utf8_lossy(&output.stderr).to_string(),
        )
    }

    fn wait_for_smoke_postgres(project: &str, compose: &Path) {
        let deadline = std::time::Instant::now() + Duration::from_secs(90);
        loop {
            // pg_isready 在 socket 目录已建立但尚未接受查询时也会成功，这里直接执行查询。
            let ready = compose_exec(
                project,
                compose,
                "db",
                &["psql", "-U", "postgres", "-tAc", "SELECT 1"],
            );
            if ready.0 && ready.1.trim() == "1" {
                return;
            }
            if std::time::Instant::now() >= deadline {
                panic!("PostgreSQL 未在 90 秒内就绪：{}", ready.2);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    fn write_smoke_bundle(
        root: &Path,
        project: &str,
        port: u16,
        marker: &str,
        fail_cache: bool,
    ) -> PathBuf {
        fs::create_dir_all(root.join("deploy/site")).unwrap();
        fs::create_dir_all(root.join("app")).unwrap();
        let cache_command = if fail_cache {
            "exit 1"
        } else {
            "mkdir -p /cache && while true; do sleep 3600; done"
        };
        let compose = format!(
            "name: {project}\n\
             services:\n\
             \x20 frontend:\n\
             \x20   image: nginx:1.27-alpine\n\
             \x20   ports:\n\
             \x20     - \"{port}:80\"\n\
             \x20   volumes:\n\
             \x20     - type: bind\n\
             \x20       source: ./site\n\
             \x20       target: /usr/share/nginx/html\n\
             \x20       read_only: true\n\
             \x20 db:\n\
             \x20   image: postgres:16-alpine\n\
             \x20   environment:\n\
             \x20     POSTGRES_PASSWORD: smoke\n\
             \x20   volumes:\n\
             \x20     - type: volume\n\
             \x20       source: db-data\n\
             \x20       target: /var/lib/postgresql/data\n\
             \x20 cache:\n\
             \x20   image: busybox:1.37\n\
             \x20   command: [\"sh\", \"-c\", \"{cache_command}\"]\n\
             \x20   volumes:\n\
             \x20     - type: volume\n\
             \x20       source: cache-data\n\
             \x20       target: /cache\n\
             volumes:\n\
             \x20 db-data:\n\
             \x20   name: {project}-db\n\
             \x20 cache-data:\n\
             \x20   name: {project}-cache\n"
        );
        let index = format!("<html><body><h1>{marker}</h1></body></html>");
        fs::write(root.join("deploy/docker-compose.yml"), &compose).unwrap();
        fs::write(root.join("deploy/site/index.html"), &index).unwrap();
        fs::write(root.join("app/version.txt"), marker).unwrap();
        let files = [
            ("deploy/docker-compose.yml", compose.as_bytes()),
            ("deploy/site/index.html", index.as_bytes()),
            ("app/version.txt", marker.as_bytes()),
        ];
        let files = files
            .iter()
            .map(|(path, bytes)| {
                serde_json::json!({
                    "path": path,
                    "size": bytes.len() as u64,
                    "sha256": crate::commands::bundle::sha256_hex(bytes),
                })
            })
            .collect::<Vec<_>>();
        let descriptor = serde_json::json!({
            "apiVersion": "deploy.desktop/bundle/v2",
            "kind": "DeploymentBundle",
            "metadata": {
                "product": "deploy-smoke",
                "displayName": "本地部署冒烟",
                "version": marker,
                "buildNumber": "1"
            },
            "runtime": {
                "type": "compose",
                "compose": "deploy/docker-compose.yml",
                "containerPrefix": project,
                "services": [
                    {"key": "frontend", "label": "网页", "role": "app", "port": port, "protocol": "TCP"},
                    {"key": "db", "label": "数据库", "role": "data", "port": 5432, "protocol": "TCP"},
                    {"key": "cache", "label": "缓存", "role": "app"}
                ],
                "data": {
                    "volumes": [
                        {"name": "db-data", "service": "db", "image": "busybox", "required": true},
                        {"name": "cache-data", "service": "cache", "image": "busybox", "required": true}
                    ],
                    "paths": []
                },
                "database": {"serviceKey": "db", "name": "smoke", "client": "psql", "port": 5432}
            },
            "components": [{
                "key": "stack",
                "label": "完整版本",
                "artifacts": ["compose", "site", "app-file"],
                "services": ["frontend", "db", "cache"]
            }],
            "artifacts": [
                {"key": "compose", "label": "Compose 清单", "source": "deploy/docker-compose.yml", "root": "deploy", "path": "docker-compose.yml", "type": "file"},
                {"key": "site", "label": "网页", "source": "deploy/site/index.html", "root": "deploy", "path": "site/index.html", "type": "file"},
                {"key": "app-file", "label": "版本文件", "source": "app/version.txt", "root": "install", "path": "data/version.txt", "type": "file"}
            ],
            "images": [
                {"name": "nginx", "ref": "nginx:1.27-alpine", "role": "base", "required": true},
                {"name": "postgres", "ref": "postgres:16-alpine", "role": "base", "required": true},
                {"name": "busybox", "ref": "busybox:1.37", "role": "base", "required": true}
            ],
            "plan": {"steps": [{"key": "deploy", "title": "部署", "hint": "本地冒烟"}]},
            "files": files
        });
        fs::write(
            root.join("bundle.json"),
            serde_json::to_vec_pretty(&descriptor).unwrap(),
        )
        .unwrap();
        root.to_path_buf()
    }
}
