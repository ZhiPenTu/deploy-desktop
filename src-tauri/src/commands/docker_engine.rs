use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockerInstallStep {
    pub step: String,
    pub status: String, // "pending", "running", "success", "failed"
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockerInstallResult {
    pub success: bool,
    pub steps: Vec<DockerInstallStep>,
    pub docker_version: Option<String>,
    pub error_message: Option<String>,
}

#[tauri::command]
pub async fn install_offline_docker_engine(
    bundle_dir: String,
) -> Result<DockerInstallResult, String> {
    crate::commands::blocking::run(move || install_offline_docker_engine_blocking(bundle_dir)).await
}

pub(crate) fn install_offline_docker_engine_blocking(
    bundle_dir: String,
) -> Result<DockerInstallResult, String> {
    install_offline_docker_engine_with_sudo_blocking(bundle_dir, None)
}

pub(crate) fn install_offline_docker_engine_with_sudo_blocking(
    bundle_dir: String,
    sudo_password: Option<String>,
) -> Result<DockerInstallResult, String> {
    let os = std::env::consts::OS;

    if os != "linux" {
        return Ok(DockerInstallResult {
            success: false,
            steps: vec![DockerInstallStep {
                step: "1".to_string(),
                status: "failed".to_string(),
                message: format!("离线安装 Docker 引擎仅适用于 Linux 服务器，当前系统为 {os}"),
            }],
            docker_version: None,
            error_message: Some(format!(
                "非 Linux 环境无需离线安装 Docker 引擎 (当前: {os})"
            )),
        });
    }

    let bundle = std::path::Path::new(&bundle_dir);
    let mut engine_dir = if bundle
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("docker-engine"))
    {
        bundle.to_path_buf()
    } else {
        bundle.join("docker-engine")
    };
    let mut extracted = None;
    let archive = if bundle.is_file() {
        Some(bundle.to_path_buf())
    } else if !engine_dir.is_dir() {
        find_bundle_archive(bundle)
    } else {
        None
    };
    if let Some(archive) = archive {
        // 本机场景下，界面生成的是一体安装包；这里在进程内解出 docker-engine，
        // 避免要求用户先手工解压。
        let temp = std::env::temp_dir().join(format!(
            "deploy-docker-bundle-{}",
            crate::core::backup::unique_suffix()
        ));
        std::fs::create_dir_all(&temp).map_err(|error| format!("无法创建临时目录：{error}"))?;
        if let Err(error) = extract_archive(&archive, &temp) {
            let _ = std::fs::remove_dir_all(&temp);
            return Ok(DockerInstallResult {
                success: false,
                steps: vec![DockerInstallStep {
                    step: "1".to_string(),
                    status: "failed".to_string(),
                    message: error.clone(),
                }],
                docker_version: None,
                error_message: Some(error),
            });
        }
        engine_dir = temp;
        extracted = Some(engine_dir.clone());
    }
    let sudo_prefix = match sudo_password.filter(|value| !value.is_empty()) {
        Some(pwd) => format!(
            "SUDO_PASS_FILE=$(mktemp /tmp/.deploy-sudo-XXXXXX)\ntrap 'rm -f \"$SUDO_PASS_FILE\"' EXIT INT TERM HUP\nchmod 600 \"$SUDO_PASS_FILE\"\nprintf '%s\\n' {} > \"$SUDO_PASS_FILE\"\nexport SUDO_PASS_FILE\n",
            crate::core::shell::quote(&pwd)
        ),
        None => String::new(),
    };
    let script = format!(
        "{}ENGINE_DIR={}\nexport ENGINE_DIR\n{}",
        sudo_prefix,
        crate::core::shell::quote(&engine_dir.to_string_lossy()),
        crate::commands::docker_bundle::install_script()
    );
    let mut command = std::process::Command::new("sh");
    command.arg("-c").arg(&script);
    let output = crate::core::process::run(
        command,
        crate::core::process::Input::Bytes(vec![]),
        crate::core::process::Options {
            timeout: std::time::Duration::from_secs(600),
            ..crate::core::process::Options::default()
        },
    )?;
    if let Some(path) = extracted {
        let _ = std::fs::remove_dir_all(path);
    }
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let mut steps = Vec::new();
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
            Some("Docker 安装未完成".to_string())
        } else {
            Some(stderr)
        },
    })
}

fn find_bundle_archive(bundle: &std::path::Path) -> Option<std::path::PathBuf> {
    let entries = std::fs::read_dir(bundle).ok()?;
    entries.flatten().map(|entry| entry.path()).find(|path| {
        path.is_file()
            && path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("docker-bundle-") && name.ends_with(".tgz"))
    })
}

fn extract_archive(archive: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|error| format!("无法读取离线包：{error}"))?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    let mut entries = archive
        .entries()
        .map_err(|error| format!("离线包无法解包：{error}"))?;
    for entry in &mut entries {
        let mut entry = entry.map_err(|error| format!("离线包内容异常：{error}"))?;
        entry
            .unpack_in(target)
            .map_err(|error| format!("解包离线包失败：{error}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_bundle(dir: &std::path::Path) -> std::path::PathBuf {
        let archive_path = dir.join("docker-bundle-x86_64.tgz");
        let file = std::fs::File::create(&archive_path).unwrap();
        let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        for name in ["docker-24.0.9.tgz", "docker-compose", "manifest.json"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, name, std::io::empty())
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
        archive_path
    }

    #[test]
    fn finds_generated_bundle_archive_in_directory() {
        let root = std::env::temp_dir().join(format!(
            "docker-engine-test-{}",
            crate::core::backup::unique_suffix()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let archive = write_bundle(&root);
        assert_eq!(find_bundle_archive(&root), Some(archive));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn extracts_bundle_into_target_directory() {
        let root = std::env::temp_dir().join(format!(
            "docker-engine-extract-{}",
            crate::core::backup::unique_suffix()
        ));
        let target = root.join("engine");
        std::fs::create_dir_all(&target).unwrap();
        let archive = write_bundle(&root);
        extract_archive(&archive, &target).unwrap();
        assert!(target.join("docker-24.0.9.tgz").is_file());
        assert!(target.join("docker-compose").is_file());
        assert!(target.join("manifest.json").is_file());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
