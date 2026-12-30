use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::Emitter;

use crate::core::compose::SEARCH_CANDIDATES;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageLoadProgress {
    pub current: usize,
    pub total: usize,
    pub image_file: String,
    pub message: String,
    pub finished: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainerStatusItem {
    pub name: String,
    pub service_key: String,
    pub state: String,       // "running", "exited", "not_created", etc.
    pub health: String,      // "healthy", "unhealthy", "starting", "none"
    pub status_text: String, // "Up 2 hours (healthy)"
    pub ports: String,
    pub image: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComposeActionResult {
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
}

/// 当前项目交付包声明的 Compose 清单，返回相对部署目录的路径。
///
/// 部署与监控必须使用同一份清单：交付包声明了变体（如局域网覆盖文件）时，
/// 变体才是目标环境实际运行的文件。
pub(crate) fn active_compose_relative() -> Option<String> {
    let bundle = crate::commands::projects::active_bundle()?;
    let spec = bundle.artifact_for_source(bundle.effective_compose())?;
    let path = spec.path.trim().trim_start_matches("./").to_string();
    if spec.root == crate::commands::bundle::ArtifactRoot::Deploy {
        return Some(path);
    }
    let deploy_prefix = bundle.deploy_source_rel().trim_matches('/').to_string();
    if deploy_prefix.is_empty() {
        Some(path)
    } else {
        path.strip_prefix(&format!("{deploy_prefix}/"))
            .map(str::to_string)
            .or(Some(path))
    }
}

fn deployed_record_compose(root: &Path) -> Option<std::path::PathBuf> {
    let mut install_candidates = vec![root.to_path_buf()];
    if let Some(parent) = root.parent() {
        if !parent.as_os_str().is_empty() {
            install_candidates.push(parent.to_path_buf());
        }
    }
    for install_dir in install_candidates {
        let record_path = install_dir.join(".deploy-desktop").join("deployed.json");
        let Ok(content) = fs::read_to_string(&record_path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
            continue;
        };
        let Some(relative) = value
            .get("effectiveCompose")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
        else {
            continue;
        };
        let rel_path = Path::new(relative);
        if !rel_path
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir))
        {
            continue;
        }
        let candidate = install_dir.join(rel_path);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_compose_file(root: &Path) -> Option<std::path::PathBuf> {
    if let Some(relative) = active_compose_relative() {
        let declared = root.join(&relative);
        if declared.is_file() {
            return Some(declared);
        }
        let nested = root.join("deploy").join(&relative);
        if nested.is_file() {
            return Some(nested);
        }
    }
    if let Some(recorded) = deployed_record_compose(root) {
        return Some(recorded);
    }
    SEARCH_CANDIDATES
        .iter()
        .map(|name| root.join(name))
        .find(|path| path.is_file())
}

/// Keep SSH probes and local execution on the same Compose search order.
/// INSTALL is shell-quoted by the caller; all candidate names are fixed here.
pub(crate) fn compose_location_script() -> String {
    let mut script = String::from("COMPOSE_FILE=\"\"\nDEPLOY=\"$INSTALL/deploy\"\n");
    // 部署记录里的生效清单优先：低配版等不带通用文件名的清单只能从这里找回。
    script.push_str(
        "RECORD=\"$INSTALL/.deploy-desktop/deployed.json\"\n\
if [ -f \"$RECORD\" ]; then\n\
  STORED=$(sed -n 's/.*\"effectiveCompose\"[[:space:]]*:[[:space:]]*\"\\([^\"]*\\)\".*/\\1/p' \"$RECORD\" | head -n 1)\n\
  case \"$STORED\" in\n\
    \"\"|/*|..|../*|*/../*) ;;\n\
    *) if [ -f \"$INSTALL/$STORED\" ]; then COMPOSE_FILE=\"$INSTALL/$STORED\"; fi ;;\n\
  esac\n\
fi\n\
if [ -z \"$COMPOSE_FILE\" ]; then\n",
    );
    for (index, name) in SEARCH_CANDIDATES.iter().enumerate() {
        let branch = if index == 0 { "if" } else { "elif" };
        script.push_str(&format!(
            "{branch} [ -f \"$INSTALL/{name}\" ]; then\n  COMPOSE_FILE=\"$INSTALL/{name}\"\n"
        ));
    }
    script.push_str(
        "fi\nfi\nif [ -n \"$COMPOSE_FILE\" ]; then DEPLOY=$(dirname \"$COMPOSE_FILE\"); fi\n",
    );
    script
}

pub fn resolve_env_files(root: &Path) -> Vec<std::path::PathBuf> {
    [
        ".env",
        "deploy/.env",
        ".env.local",
        "deploy/.env.local",
    ]
    .iter()
    .map(|name| root.join(name))
    .filter(|path| path.is_file())
    .collect()
}

/// 交付包的部署根目录不一定是 `deploy`，这里按实际部署目录补齐环境变量文件。
pub fn resolve_env_files_for(install_dir: &Path, deploy_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = resolve_env_files(install_dir);
    for name in [".env", ".env.local"] {
        let path = deploy_dir.join(name);
        if path.is_file() && !files.contains(&path) {
            files.push(path);
        }
    }
    files
}

/// 本机 Compose 操作可能从安装根目录或部署目录发起；环境变量文件要按
/// 「安装根目录 + 部署目录」一起解析，否则 Compose 插值会因为缺少必填变量直接失败。
pub fn resolve_env_files_for_dir(dir: &Path) -> Vec<std::path::PathBuf> {
    // 部署目录取自 Compose 清单实际所在位置，调用方传安装根目录或部署目录都成立。
    let deploy_dir = resolve_compose_file(dir)
        .and_then(|file| file.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| dir.to_path_buf());
    let install_dir = match deploy_dir.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => deploy_dir.clone(),
    };
    let mut files = resolve_env_files_for(&install_dir, &deploy_dir);
    if files.is_empty() {
        files = resolve_env_files(dir);
    }
    files
}

/// Compose 的原始输出不直接抛给用户，这里给出可操作的中文提示。
fn compose_failure_hint(stderr: &str) -> String {
    let first = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    if first.contains("is missing a value") || first.contains("is not set") {
        return "Compose 配置缺少必填环境变量，请在部署目录的 .env 或 .env.local 中补全后重试"
            .to_string();
    }
    if first.contains("no such service") {
        return "Compose 清单中没有该服务，请确认所选服务与部署清单一致".to_string();
    }
    if super::docker_setup::docker_socket_permission_denied(stderr) {
        return "Docker 权限不足，请把当前用户加入 docker 用户组后重新登录".to_string();
    }
    "命令未执行成功，请检查部署目录与服务配置后重试".to_string()
}

fn is_compose_warning(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("warn")
        || lower.starts_with("warning")
        || lower.contains("level=warning")
}

/// 在通用提示之外识别 Windows 上最常见的 Compose 启动失败原因，
/// 并把首条错误带入提示；Compose 的警告行不参与判断，避免掩盖真实错误。
pub(crate) fn compose_failure_message(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !is_compose_warning(line))
        .collect();
    let contains = |marker: &str| {
        lines
            .iter()
            .any(|line| line.to_ascii_lowercase().contains(marker))
    };
    if contains("unknown flag") || contains("flag provided but not defined") {
        if contains("pull") {
            return String::from(
                "当前 Docker Compose 版本不支持 --pull，请升级 Docker Compose 后重试",
            );
        }
        return String::from(
            "当前 Docker Compose 版本不支持本次更新所需的命令参数，请升级 Docker Compose 后重试",
        );
    }
    if contains("all predefined address pools have been fully subnetted") {
        return String::from("Docker 网络地址池已用完，请清理未使用的 Docker 网络后重试");
    }
    if contains("container name") && contains("already in use") {
        return String::from("存在同名容器仍在使用，请先停止并移除冲突容器后重试");
    }
    if contains("dependency failed to start") || contains("is unhealthy") {
        return String::from("依赖服务未能正常启动，请查看执行详情中的容器日志，处理后重试");
    }
    if contains("no such image") || contains("pull access denied") || contains("manifest unknown") {
        return String::from("本机缺少服务所需镜像，请补齐镜像后重新比对");
    }
    if contains("does not match the specified platform")
        || contains("no matching manifest")
        || (contains("operating system") && contains("cannot be used"))
    {
        return String::from(
            "镜像与当前 Docker 平台不匹配，请确认 Docker 使用 Linux 容器，并导入与目标架构一致的镜像",
        );
    }
    if contains("has active endpoints") {
        return String::from("Docker 网络仍被运行中的容器占用，请先停止相关服务后重试");
    }
    if contains("no space left on device") {
        return String::from("目标磁盘空间不足，请清理磁盘后重试");
    }
    if contains("ports are not available")
        || contains("port is already allocated")
        || contains("only one usage of each socket address")
        || (contains("bind:") && contains("access permissions"))
        || (contains("bind:") && contains("requested address is not valid"))
    {
        return String::from(
            "Docker 无法绑定服务端口：端口可能已被占用、监听地址无效，或被 Windows 的保留端口范围占用。请检查 Compose 清单中的端口与监听地址，或关闭占用端口的程序后重试",
        );
    }
    if contains("invalid mount config") || contains("bind source path does not exist") {
        return String::from(
            "Docker 未找到要挂载的部署文件，请确认交付包已完整写入部署目录，并确认 Docker 可以访问该磁盘后重试",
        );
    }
    if contains("mount denied")
        || contains("mounts denied")
        || contains("path is not shared")
        || contains("is not shared from the host")
        || (contains("source path") && contains("\\\\?\\"))
    {
        return String::from(
            "Docker 无法访问部署目录，请确认部署目录位于本机磁盘，并在 Docker Desktop 中允许共享该磁盘后重试",
        );
    }
    let hint = compose_failure_hint(&lines.join("\n"));
    if hint.starts_with("命令未执行成功") {
        if let Some(first) = lines.first() {
            let detail: String = first.chars().take(240).collect();
            let detail = crate::logging::redact_message(&detail);
            if !detail.is_empty() {
                return format!(
                    "命令未执行成功：{detail}。请展开执行详情查看完整输出，并检查部署目录与服务配置后重试"
                );
            }
        }
    }
    hint
}

/// 交付包通过 bind mount 替换产物，compose 不会因此重建容器；
/// 这里返回需要重启才能加载新产物的容器名。
pub fn artifact_containers() -> Vec<String> {
    let profile = super::profile::deployment_profile();
    profile
        .restart_services
        .iter()
        .map(|service| profile.container_name(service))
        .collect()
}

fn resolve_offline_image_files(
    bundle_dir: &str,
    files: Option<Vec<String>>,
) -> Result<Vec<PathBuf>, String> {
    let raw = bundle_dir.trim();
    if raw.is_empty() {
        return Err("请指定离线镜像目录".to_string());
    }
    let (_, images_dir) = super::image_manager::resolve_images_dir(raw);
    if !images_dir.is_dir() {
        return Err(format!("镜像目录不存在: {}", images_dir.display()));
    }

    let mut tar_files = if let Some(files) = files {
        let mut selected = Vec::new();
        for raw in files {
            let name = raw.trim();
            let path = Path::new(name);
            let lowercase = name.to_ascii_lowercase();
            if name.is_empty()
                || name == "."
                || name == ".."
                || path.components().count() != 1
                || !(lowercase.ends_with(".tar")
                    || lowercase.ends_with(".tgz")
                    || lowercase.ends_with(".tar.gz"))
            {
                return Err(format!("镜像包文件名无效: {name}"));
            }
            let file = images_dir.join(name);
            if !file.is_file() {
                return Err(format!("镜像包文件不存在: {}", file.display()));
            }
            selected.push(file);
        }
        selected
    } else {
        let mut found = Vec::new();
        if let Ok(entries) = fs::read_dir(&images_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(ext) = path.extension() {
                    if ext == "tar" || ext == "tgz" || path.to_string_lossy().ends_with(".tar.gz") {
                        found.push(path);
                    }
                }
            }
        }
        found
    };

    if tar_files.is_empty() {
        return Err("镜像目录中未找到任何 .tar 镜像文件".to_string());
    }

    tar_files.sort();
    tar_files.dedup();
    Ok(tar_files)
}

#[tauri::command]
pub async fn load_offline_images(
    window: tauri::Window,
    bundle_dir: String,
    files: Option<Vec<String>>,
) -> Result<Vec<String>, String> {
    let tar_files = resolve_offline_image_files(&bundle_dir, files)?;
    let total = tar_files.len();
    let mut loaded = Vec::new();

    for (idx, tar_path) in tar_files.iter().enumerate() {
        let file_name = tar_path
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_default();

        let _ = window.emit(
            "image-load-progress",
            ImageLoadProgress {
                current: idx + 1,
                total,
                image_file: file_name.clone(),
                message: format!("正在导入镜像 [{}/{}] {} ...", idx + 1, total, file_name),
                finished: false,
            },
        );

        let output = super::docker_setup::docker_command()
            .args(["load", "-i"])
            .arg(crate::core::path_guard::docker_path(tar_path))
            .output();

        match output {
            Ok(out) if out.status.success() => {
                let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
                loaded.push(format!("{}: {}", file_name, msg));
            }
            Ok(out) => {
                let err_msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(format!("导入镜像 {} 失败: {}", file_name, err_msg));
            }
            Err(e) => {
                return Err(format!("调用 docker load 命令出错: {}", e));
            }
        }
    }

    let _ = window.emit(
        "image-load-progress",
        ImageLoadProgress {
            current: total,
            total,
            image_file: "ALL".to_string(),
            message: "全部离线 Docker 镜像加载完成！".to_string(),
            finished: true,
        },
    );

    Ok(loaded)
}

#[tauri::command]
pub async fn get_containers_status() -> Result<Vec<ContainerStatusItem>, String> {
    crate::commands::blocking::run(move || get_containers_status_blocking()).await
}

fn discover_local_project_containers(install_dir: &str) -> Vec<(String, String)> {
    let target = super::projects::derive_install_dir_from_working_dir(install_dir);
    if target.is_empty() {
        return Vec::new();
    }
    let output = super::docker_setup::docker_command()
        .args([
            "ps",
            "-a",
            "--format",
            "{{.Names}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Label \"com.docker.compose.project.working_dir\"}}",
        ])
        .output();
    let Ok(out) = output else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let norm = |value: &str| {
        let clean = super::projects::derive_install_dir_from_working_dir(value)
            .replace('\\', "/");
        if cfg!(windows) {
            clean.to_ascii_lowercase()
        } else {
            clean
        }
    };
    let expected = norm(&target);
    let mut items = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() < 3 {
            continue;
        }
        let name = fields[0].trim().trim_start_matches('/');
        let service = fields[1].trim();
        let working_dir = fields[2].trim();
        if name.is_empty() || working_dir.is_empty() {
            continue;
        }
        if norm(working_dir) == expected {
            let service_key = if service.is_empty() { name } else { service };
            items.push((name.to_string(), service_key.to_string()));
        }
    }
    items
}

pub(crate) fn get_containers_status_blocking() -> Result<Vec<ContainerStatusItem>, String> {
    let mut target_containers = super::profile::deployment_profile().container_entries();
    if target_containers.is_empty() {
        if let Some(project) = super::projects::active_project() {
            target_containers = discover_local_project_containers(&project.install_dir);
        }
    }

    let mut results = Vec::new();

    for (c_name, svc_key) in target_containers {
        // 使用 docker inspect 获取详细信息
        let output = super::docker_setup::docker_command()
            .args([
                "inspect",
                "--format",
                "{{.State.Status}}|{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}|{{.Config.Image}}",
                &c_name,
            ])
            .output();

        match output {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let parts: Vec<&str> = text.split('|').collect();
                let state = parts.first().unwrap_or(&"unknown").to_string();
                let health = parts.get(1).unwrap_or(&"none").to_string();
                let image = parts.get(2).unwrap_or(&"").to_string();

                // 获取运行端口及简要状态字符串
                let ps_out = super::docker_setup::docker_command()
                    .args(["ps", "-a", "--filter", &format!("name=^{}$", c_name), "--format", "{{.Status}}\t{{.Ports}}"])
                    .output();

                let (status_text, ports) = if let Ok(po) = ps_out {
                    let po_text = String::from_utf8_lossy(&po.stdout).trim().to_string();
                    let ps_parts: Vec<&str> = po_text.split('\t').collect();
                    (
                        ps_parts.first().unwrap_or(&"").to_string(),
                        ps_parts.get(1).unwrap_or(&"").to_string(),
                    )
                } else {
                    ("".to_string(), "".to_string())
                };

                results.push(ContainerStatusItem {
                    name: c_name,
                    service_key: svc_key,
                    state,
                    health,
                    status_text,
                    ports,
                    image,
                });
            }
            _ => {
                results.push(ContainerStatusItem {
                    name: c_name,
                    service_key: svc_key,
                    state: "not_created".to_string(),
                    health: "none".to_string(),
                    status_text: "容器未创建".to_string(),
                    ports: "".to_string(),
                    image: "".to_string(),
                });
            }
        }
    }

    Ok(results)
}

#[tauri::command]
pub async fn docker_compose_action(
    deploy_dir: String,
    action: String, // "up", "stop", "restart", "down"
    service: Option<String>,
) -> Result<ComposeActionResult, String> {
    crate::commands::blocking::run(move || {
        docker_compose_action_blocking(deploy_dir, action, service)
    })
    .await
}

fn remove_local_compose_resources(
    base_args: &[String],
    working_dir: &Path,
    action: &str,
) -> Result<ComposeActionResult, String> {
    let mut cfg_args = base_args.to_vec();
    cfg_args.extend(["config".to_string(), "--format".to_string(), "json".to_string()]);
    let cfg_out = super::docker_setup::docker_command()
        .args(&cfg_args)
        .current_dir(crate::core::path_guard::docker_path(working_dir))
        .output()
        .map_err(|error| format!("无法解析 Compose 项目配置：{error}"))?;
    if !cfg_out.status.success() {
        let stderr = String::from_utf8_lossy(&cfg_out.stderr).trim().to_string();
        return Ok(ComposeActionResult {
            success: false,
            output: stderr.clone(),
            error: Some(if stderr.is_empty() {
                "无法解析当前 Compose 项目名称".to_string()
            } else {
                compose_failure_message(&stderr)
            }),
        });
    }
    let project_name = serde_json::from_slice::<serde_json::Value>(&cfg_out.stdout)
        .ok()
        .and_then(|val| val.get("name").and_then(serde_json::Value::as_str).map(str::to_string))
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| "无法从 Compose 清单中解析项目名称".to_string())?;

    let is_volume = action == "remove_volumes";
    let (resource_cmd, label_name, in_use_hint) = if is_volume {
        ("volume", "数据卷", "存在容器正在使用数据卷，请先删除容器后再删除卷。")
    } else {
        ("network", "网络", "存在容器仍连接到网络，请先删除容器后再删除网络。")
    };

    let list_out = super::docker_setup::docker_command()
        .args([
            resource_cmd,
            "ls",
            "-q",
            "--filter",
            &format!("label=com.docker.compose.project={project_name}"),
        ])
        .output()
        .map_err(|error| format!("查询项目{label_name}失败：{error}"))?;
    if !list_out.status.success() {
        let stderr = String::from_utf8_lossy(&list_out.stderr).trim().to_string();
        return Ok(ComposeActionResult {
            success: false,
            output: stderr.clone(),
            error: Some(format!("查询项目{label_name}失败：{stderr}")),
        });
    }
    let items: Vec<String> = String::from_utf8_lossy(&list_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect();
    if items.is_empty() {
        return Ok(ComposeActionResult {
            success: true,
            output: format!("未发现可删除的项目{label_name}"),
            error: None,
        });
    }

    let mut rm_cmd = super::docker_setup::docker_command();
    rm_cmd.args([resource_cmd, "rm"]);
    rm_cmd.args(&items);
    let rm_out = rm_cmd
        .output()
        .map_err(|error| format!("删除项目{label_name}失败：{error}"))?;
    let stdout = String::from_utf8_lossy(&rm_out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&rm_out.stderr).trim().to_string();
    let combined = format!("{stdout}\n{stderr}").trim().to_string();
    if rm_out.status.success() {
        Ok(ComposeActionResult {
            success: true,
            output: format!("已删除 {} 个项目{label_name}：{}", items.len(), items.join("、")),
            error: None,
        })
    } else {
        let lower = stderr.to_lowercase();
        let message = if lower.contains("in use") || lower.contains("active endpoints") {
            in_use_hint.to_string()
        } else if stderr.is_empty() {
            format!("删除项目{label_name}失败")
        } else {
            stderr
        };
        Ok(ComposeActionResult {
            success: false,
            output: combined,
            error: Some(message),
        })
    }
}

pub(crate) fn docker_compose_action_blocking(
    deploy_dir: String,
    action: String, // "up", "stop", "restart", "down"
    service: Option<String>,
) -> Result<ComposeActionResult, String> {
    let root = Path::new(&deploy_dir);
    let compose_file = resolve_compose_file(root).ok_or_else(|| {
        format!(
            "{deploy_dir} 及其 deploy/ 子目录下均未找到 docker-compose.lan.yml 或 docker-compose.yml"
        )
    })?;
    log::info!(
        target: "compose",
        "执行 Compose 操作：动作={} 目录={} 清单={} 服务={}",
        action,
        root.display(),
        compose_file.display(),
        service.clone().unwrap_or_else(|| "全部".to_string())
    );

    let mut args = vec!["compose".to_string()];
    for env_file in resolve_env_files_for_dir(root) {
        args.push("--env-file".to_string());
        args.push(
            crate::core::path_guard::docker_path(&env_file)
                .to_string_lossy()
                .to_string(),
        );
    }
    args.push("-f".to_string());
    args.push(
        crate::core::path_guard::docker_path(&compose_file)
            .to_string_lossy()
            .to_string(),
    );

    // 离线镜像按摘要绑定为不可变 ID；原 Compose 始终是首个 -f，项目目录保持不变。
    if action == "up" {
        let install = super::deployment_image_bindings::active_install_root(&deploy_dir);
        if let Some(override_file) =
            super::deployment_image_bindings::local_override(Path::new(&install), &compose_file)?
        {
            args.push("-f".to_string());
            args.push(
                crate::core::path_guard::docker_path(&override_file)
                    .display()
                    .to_string(),
            );
        }
    }

    match action.as_str() {
        "up" => {
            args.push("up".to_string());
            args.push("-d".to_string());
            // 交付包里已删除的服务需要一并回收，否则旧容器会继续占用端口与资源。
            if service.is_none() {
                args.push("--remove-orphans".to_string());
            }
            if let Some(s) = service {
                args.push(s);
            }
        }
        "stop" => {
            args.push("stop".to_string());
            if let Some(s) = service {
                args.push(s);
            }
        }
        "restart" => {
            args.push("restart".to_string());
            if let Some(s) = service {
                args.push(s);
            }
        }
        "down" => {
            args.push("down".to_string());
        }
        "remove_containers" => {
            args.push("rm".to_string());
            args.push("-s".to_string());
            args.push("-f".to_string());
            if let Some(s) = service {
                args.push(s);
            }
        }
        "remove_volumes" | "remove_networks" => {
            return remove_local_compose_resources(
                &args,
                compose_file.parent().unwrap_or(root),
                action.as_str(),
            );
        }
        _ => return Err(format!("不支持的 Compose 操作: {}", action)),
    }

    let output = super::docker_setup::docker_command()
        .args(&args)
        .current_dir(crate::core::path_guard::docker_path(
            compose_file.parent().unwrap_or(root),
        ))
        .output();

    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout).to_string();
            let stderr = String::from_utf8_lossy(&out.stderr).to_string();
            let mut combined = format!("{}\n{}", stdout, stderr).trim().to_string();
            if out.status.success() {
                if action == "up" {
                    let containers = artifact_containers();
                    if !containers.is_empty() {
                        match super::docker_setup::docker_command()
                            .arg("restart")
                            .args(&containers)
                            .output()
                        {
                            Ok(restart) if restart.status.success() => {
                                combined.push_str(&format!(
                                    "\n已重启交付产物容器: {}",
                                    containers.join(", ")
                                ));
                            }
                            Ok(restart) => {
                                let detail =
                                    String::from_utf8_lossy(&restart.stderr).trim().to_string();
                                return Ok(ComposeActionResult {
                                    success: false,
                                    output: combined,
                                    error: Some(format!("重启交付产物容器失败: {detail}")),
                                });
                            }
                            Err(e) => {
                                return Ok(ComposeActionResult {
                                    success: false,
                                    output: combined,
                                    error: Some(format!("执行 docker restart 失败: {e}")),
                                });
                            }
                        }
                    }
                }
                Ok(ComposeActionResult {
                    success: true,
                    output: combined,
                    error: None,
                })
            } else {
                log::warn!(
                    target: "compose",
                    "Compose 操作未成功：动作={} 目录={} 输出={}",
                    action,
                    deploy_dir,
                    combined.replace('\n', " ")
                );
                Ok(ComposeActionResult {
                    success: false,
                    output: combined,
                    error: Some(compose_failure_message(&stderr)),
                })
            }
        }
        Err(e) => {
            log::error!(target: "compose", "执行 Compose 操作失败：动作={} 目录={}：{}", action, deploy_dir, e);
            Err(format!("执行 docker compose 失败: {}", e))
        }
    }
}

#[tauri::command]
pub async fn get_service_logs(container_name: String, tail: u32) -> Result<String, String> {
    crate::commands::blocking::run(move || get_service_logs_blocking(container_name, tail)).await
}

pub(crate) fn get_service_logs_blocking(container_name: String, tail: u32) -> Result<String, String> {
    let output = super::docker_setup::docker_command()
        .args(["logs", "--tail", &tail.to_string(), &container_name])
        .output();

    match output {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            Ok(format!("{}\n{}", stdout, stderr).trim().to_string())
        }
        Err(e) => Err(format!("读取容器日志失败: {}", e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(name: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("deploy-desktop-{name}-{stamp}"))
    }

    #[test]
    fn resolves_compose_file_under_deploy_subdir() {
        let root = temp_root("resolve");
        fs::create_dir_all(root.join("deploy")).unwrap();
        fs::write(root.join("deploy/docker-compose.yml"), "name: lan\n").unwrap();

        let found = resolve_compose_file(&root).expect("compose file");
        assert_eq!(found, root.join("deploy/docker-compose.yml"));

        fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn ssh_and_local_compose_locations_match_for_root_and_nested_layouts() {
        let root = temp_root("compose-layout's directory");
        fs::create_dir_all(root.join("deploy")).unwrap();
        for name in [
            "deploy/docker-compose.yml", "deploy/docker-compose.lan.yml",
            "docker-compose.yml", "docker-compose.lan.yml",
        ] {
            fs::write(root.join(name), "services: {}\n").unwrap();
            let script = format!(
                "set -eu\nINSTALL={}\n{}\nprintf '%s\\n%s\\n' \"$COMPOSE_FILE\" \"$DEPLOY\"\n",
                super::super::remote_ssh::shell_quote(&root.to_string_lossy()),
                compose_location_script(),
            );
            let output = Command::new("sh").args(["-c", &script]).output().unwrap();
            assert!(output.status.success());
            let text = String::from_utf8(output.stdout).unwrap();
            let lines: Vec<_> = text.lines().collect();
            let expected = root.join(name);
            assert_eq!(resolve_compose_file(&root).unwrap(), expected);
            assert_eq!(lines[0], expected.to_str().unwrap());
            assert_eq!(lines[1], expected.parent().unwrap().to_str().unwrap());
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn compose_failures_surface_actionable_reason() {
        let port = compose_failure_message(
            "Error response from daemon: Ports are not available: exposing port TCP 0.0.0.0:8080 -> 0.0.0.0:0: listen tcp4 0.0.0.0:8080: bind: An attempt was made to access a socket in a way forbidden by its access permissions.",
        );
        assert!(port.contains("端口"));
        assert!(port.contains("Windows"));

        let mount = compose_failure_message(
            "Error response from daemon: invalid mount config for type \"bind\": bind source path does not exist: /opt/demo",
        );
        assert!(mount.contains("未找到要挂载的部署文件"), "{mount}");

        let verbatim = compose_failure_message(
            "Error response from daemon: mount denied: the source path \\\\?\\D:\\400mbushu\\deploy\\site is not a valid Windows path",
        );
        assert!(verbatim.contains("无法访问部署目录"), "{verbatim}");
        assert!(!verbatim.contains("扩展前缀"), "{verbatim}");

        let plural = compose_failure_message("Mounts denied: path D:\\deploy is not shared");
        assert!(plural.contains("无法访问部署目录"), "{plural}");

        let other = compose_failure_message("unknown flag: --remove-orphans");
        assert!(other.contains("升级 Docker Compose"), "{other}");

        let warned = compose_failure_message(
            "WARN[0000] The \"OPTIONAL_X\" variable is not set. Defaulting to a blank string.\nError response from daemon: Ports are not available: exposing port TCP 0.0.0.0:9000 -> 0.0.0.0:0: listen tcp4 0.0.0.0:9000: bind: An attempt was made to access a socket in a way forbidden by its access permissions.",
        );
        assert!(warned.contains("端口"));
        assert!(!warned.contains("环境变量"));

        let redacted = compose_failure_message(
            "Error response from daemon: failed https://user:demo-value@example.com/v2/",
        );
        assert!(!redacted.contains("demo-value"));
        assert!(redacted.contains("***@example.com"));

        let quoted = compose_failure_message(
            "Get \"https://registry.example.com/v2/?token=demo-token\": dial tcp: connectex failed",
        );
        assert!(!quoted.contains("demo-token"));
        assert!(quoted.contains("https://registry.example.com/v2/?…"));

        assert!(compose_failure_message("").contains("命令未执行成功"));
    }

    #[test]
    fn compose_failures_cover_platform_and_resource_conflicts() {
        let pull = compose_failure_message("unknown flag: --pull");
        assert!(pull.contains("不支持 --pull"), "{pull}");

        let network = compose_failure_message(
            "Error response from daemon: all predefined address pools have been fully subnetted",
        );
        assert!(network.contains("网络地址池"), "{network}");

        let platform = compose_failure_message(
            "Error response from daemon: image with reference demo/api:1 was found but does not match the specified platform",
        );
        assert!(platform.contains("平台不匹配"), "{platform}");

        let conflict = compose_failure_message(
            "Error response from daemon: Conflict. The container name \"/demo-api-1\" is already in use by container \"abc\".",
        );
        assert!(conflict.contains("同名容器"), "{conflict}");

        let dependency =
            compose_failure_message("dependency failed to start: container demo-api-1 is unhealthy");
        assert!(dependency.contains("依赖服务"), "{dependency}");
    }

    #[test]
    fn compose_env_files_cover_install_root_and_deploy_dir() {
        let root = temp_root("env-files");
        fs::create_dir_all(root.join("deploy")).unwrap();
        fs::write(root.join("deploy/docker-compose.lan.yml"), "services: {}\n").unwrap();
        fs::write(root.join("deploy/.env"), "TUNNEL_TOKEN=\n").unwrap();
        fs::write(root.join(".env.local"), "OB_TENANT_PASSWORD=x\n").unwrap();

        let from_deploy = resolve_env_files_for_dir(&root.join("deploy"));
        assert_eq!(
            from_deploy,
            vec![root.join("deploy/.env"), root.join(".env.local")],
            "从部署目录发起时也要带上安装根目录的环境变量文件"
        );

        let from_root = resolve_env_files_for_dir(&root);
        assert_eq!(from_root, from_deploy);

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_compose_file_reads_effective_compose_from_deployed_record() {
        let root = temp_root("deployed-record-compose");
        fs::create_dir_all(root.join("deploy")).unwrap();
        fs::create_dir_all(root.join(".deploy-desktop")).unwrap();
        let lowmem = root.join("deploy/docker-compose.lowmem.yml");
        fs::write(&lowmem, "services: {}\n").unwrap();
        fs::write(
            root.join(".deploy-desktop/deployed.json"),
            r#"{"effectiveCompose": "deploy/docker-compose.lowmem.yml"}"#,
        )
        .unwrap();

        assert_eq!(resolve_compose_file(&root), Some(lowmem.clone()));
        assert_eq!(resolve_compose_file(&root.join("deploy")), Some(lowmem));

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn offline_image_files_resolve_unified_images_dir_without_duplicating() {
        let root = temp_root("offline-images-leaf");
        let images = root.join("deploy-cabin").join("images");
        fs::create_dir_all(&images).unwrap();
        let tar = images.join("backend.tar");
        fs::write(&tar, b"tar-bytes").unwrap();

        // 直接传入统一的离线镜像目录 .../deploy-cabin/images 时不再拼第二层 images。
        let direct = resolve_offline_image_files(
            &images.to_string_lossy(),
            Some(vec!["backend.tar".to_string()]),
        )
        .unwrap();
        assert_eq!(direct, vec![tar.clone()]);

        // 传入上级目录 .../deploy-cabin 时也能解析到其中的 images 子目录。
        let from_parent = resolve_offline_image_files(
            &root.join("deploy-cabin").to_string_lossy(),
            Some(vec!["backend.tar".to_string()]),
        )
        .unwrap();
        assert_eq!(from_parent, vec![tar]);

        // 传入自定义平铺目录（不叫 images）时也能直接读取。
        let custom = root.join("my-offline");
        fs::create_dir_all(&custom).unwrap();
        let custom_tar = custom.join("redis.tar.gz");
        fs::write(&custom_tar, b"tgz-bytes").unwrap();
        let from_custom = resolve_offline_image_files(&custom.to_string_lossy(), None).unwrap();
        assert_eq!(from_custom, vec![custom_tar]);

        // 缺失的 images 目录报错路径不包含 images/images。
        let missing = root.join("absent").join("images");
        let err = resolve_offline_image_files(&missing.to_string_lossy(), None).unwrap_err();
        assert!(err.contains(&missing.display().to_string()), "{err}");
        assert!(
            !err.contains(&missing.join("images").display().to_string()),
            "{err}"
        );

        fs::remove_dir_all(&root).ok();
    }

}
