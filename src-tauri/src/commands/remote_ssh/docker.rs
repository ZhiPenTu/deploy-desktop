//! 远程 Docker 引擎安装、镜像导入与 Compose 操作。

use super::*;

pub(crate) fn install_remote_docker_engine_blocking(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    bundle_dir: String,
) -> Result<DockerInstallResult, String> {
    install_remote_docker_engine_with_sudo_blocking(host, port, user, key_path, bundle_dir, None)
}

pub(crate) fn install_remote_docker_engine_with_sudo_blocking(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    bundle_dir: String,
    sudo_password: Option<String>,
) -> Result<DockerInstallResult, String> {
    let key = resolve_existing_key(key_path, &host)?;
    let trimmed = bundle_dir.trim().trim_end_matches('/');
    let engine_dir = if trimmed == "docker-engine" || trimmed.ends_with("/docker-engine") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/docker-engine")
    };
    let mut steps = Vec::new();

    let sudo_prefix = match sudo_password.filter(|value| !value.is_empty()) {
        Some(pwd) => format!(
            "SUDO_PASS_FILE=$(mktemp /tmp/.deploy-sudo-XXXXXX)\ntrap 'rm -f \"$SUDO_PASS_FILE\"' EXIT INT TERM HUP\nchmod 600 \"$SUDO_PASS_FILE\"\nprintf '%s\\n' {} > \"$SUDO_PASS_FILE\"\nexport SUDO_PASS_FILE\n",
            shell_quote(&pwd)
        ),
        None => String::new(),
    };
    let full_script = format!(
        "{}ENGINE_DIR={}\nexport ENGINE_DIR\n{}",
        sudo_prefix,
        shell_quote(&engine_dir),
        crate::commands::docker_bundle::install_script()
    );
    let output = run_ssh_script(&host, port, &user, key.as_deref(), &full_script)?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    for line in stdout.lines() {
        let Some(rest) = line.strip_prefix("STEP|") else {
            continue;
        };
        let parts: Vec<&str> = rest.splitn(3, '|').collect();
        if parts.len() != 3 {
            continue;
        }
        steps.push(DockerInstallStep {
            step: parts[0].to_string(),
            status: parts[1].to_string(),
            message: parts[2].to_string(),
        });
    }
    if steps.is_empty() {
        steps.push(DockerInstallStep {
            step: "1".to_string(),
            status: "failed".to_string(),
            message: if stderr.is_empty() {
                "安装脚本没有返回执行结果".to_string()
            } else {
                stderr.clone()
            },
        });
    }
    let docker_version = stdout
        .lines()
        .find(|line| line.contains("Docker 守护进程运行正常"))
        .map(str::to_string);
    Ok(DockerInstallResult {
        success: output.status.success(),
        steps,
        docker_version,
        error_message: if output.status.success() {
            None
        } else if stderr.is_empty() {
            Some("远程主机 Docker 安装未完成".to_string())
        } else {
            Some(stderr)
        },
    })
}

pub(crate) fn remote_docker_compose_action_blocking(
    host: String,
    port: u16,
    user: String,
    key_path: Option<String>,
    deploy_dir: String,
    action: String,
    service: Option<String>,
) -> Result<ComposeActionResult, String> {
    let key = resolve_existing_key(key_path, &host)?;
    let mut result = remote_compose_action(
        &host,
        port,
        &user,
        key.as_deref(),
        &deploy_dir,
        &action,
        service,
    )?;
    if action == "up" && result.success {
        let containers = crate::commands::docker_ops::artifact_containers();
        if !containers.is_empty() {
            let names = containers
                .iter()
                .map(|name| shell_quote(name))
                .collect::<Vec<_>>()
                .join(" ");
            let restart = run_ssh_script(
                &host,
                port,
                &user,
                key.as_deref(),
                &format!("docker restart {names}"),
            )?;
            if restart.status.success() {
                result
                    .output
                    .push_str(&format!("\n已重启交付产物容器: {}", containers.join(", ")));
            } else {
                let stderr = String::from_utf8_lossy(&restart.stderr).trim().to_string();
                result.success = false;
                result.error = Some(format!("重启交付产物容器失败: {stderr}"));
            }
        }
    }
    Ok(result)
}
