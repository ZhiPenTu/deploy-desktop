//! SSH 连接与远程脚本执行的公共能力。
//!
//! 其他命令模块通过 `commands::remote_ssh` 使用这里的命令拼装、超时与错误解释，
//! 不各自实现一份 SSH 调用。

use std::process::{Command, Output};

use super::*;

pub(crate) fn find_binary(name: &str) -> String {
    if name == "docker" {
        return crate::commands::docker_setup::find_docker_binary()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_else(|| name.to_string());
    }
    if cfg!(windows) {
        let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let candidates = [
            format!("{system_root}\\System32\\OpenSSH\\{name}.exe"),
            format!("{system_root}\\System32\\{name}.exe"),
        ];
        if let Some(path) = candidates
            .into_iter()
            .find(|candidate| Path::new(candidate).is_file())
        {
            return path;
        }
    }
    let candidates = [
        format!("/usr/bin/{name}"),
        format!("/bin/{name}"),
        format!("/usr/local/bin/{name}"),
        format!("/opt/homebrew/bin/{name}"),
    ];
    candidates
        .into_iter()
        .find(|candidate| Path::new(candidate).is_file())
        .unwrap_or_else(|| name.to_string())
}

pub(crate) fn ensure_ssh_client() -> Result<(), String> {
    let mut command = Command::new(find_binary("ssh"));
    crate::core::process::hide_console(&mut command);
    match command.arg("-V").output() {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(ssh_missing_message()),
        Err(error) => Err(format!("无法启动 SSH 客户端：{error}")),
    }
}

pub(crate) fn ensure_ssh_keygen() -> Result<(), String> {
    let mut command = Command::new(find_binary("ssh-keygen"));
    crate::core::process::hide_console(&mut command);
    match command.arg("-?").output() {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(windows)]
            return Err("未检测到 ssh-keygen。请在 Windows 设置 → 应用 → 可选功能中安装「OpenSSH 客户端」。".to_string());
            #[cfg(not(windows))]
            return Err("未检测到 ssh-keygen，请先安装 OpenSSH 客户端。".to_string());
        }
        Err(error) => Err(format!("无法启动 ssh-keygen：{error}")),
    }
}

fn ssh_missing_message() -> String {
    #[cfg(windows)]
    {
        "未检测到 SSH 客户端。请在 Windows 设置 → 应用 → 可选功能中安装「OpenSSH 客户端」，安装后重试。"
            .to_string()
    }
    #[cfg(not(windows))]
    {
        "未检测到 ssh 命令，请先安装 OpenSSH 客户端后重试。".to_string()
    }
}

pub(crate) fn expand_tilde(raw: &str) -> String {
    let value = raw.trim();
    if value == "~" {
        return dirs::home_dir()
            .map(|home| home.to_string_lossy().to_string())
            .unwrap_or_else(|| value.to_string());
    }
    if let Some(rest) = value.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    value.to_string()
}

pub(crate) fn default_key_path(host: &str) -> String {
    let home = dirs::home_dir().unwrap_or_else(|| Path::new("/tmp").to_path_buf());
    home.join(".ssh")
        .join(format!("id_ed25519_{}", host.replace('.', "_")))
        .to_string_lossy()
        .to_string()
}

pub(crate) fn resolve_key_target(custom: Option<String>, host: &str) -> String {
    match custom {
        Some(raw) if !raw.trim().is_empty() => expand_tilde(&raw),
        _ => default_key_path(host),
    }
}

#[cfg(unix)]
pub(crate) fn ensure_key_permissions(path: &str) -> Result<(), String> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    if let Ok(meta) = fs::metadata(path) {
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            if meta.is_file() {
                let mut perms = meta.permissions();
                perms.set_mode(0o600);
                if fs::set_permissions(path, perms).is_ok() {
                    log::info!(
                        target: "ssh",
                        "已自动将私钥文件权限从 {:o} 收紧为 600: {}",
                        mode,
                        path
                    );
                    return Ok(());
                }
            }
            return Err(format!(
                "私钥文件权限过宽（当前 {mode:o}），且无法自动调整，请确认当前用户对该文件有修改权限后重试：{path}"
            ));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn ensure_key_permissions(_path: &str) -> Result<(), String> {
    Ok(())
}

fn ssh_base_command_with_policy(
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    strict_host_key: bool,
) -> Command {
    let mut cmd = Command::new(find_binary("ssh"));
    crate::core::process::hide_console(&mut cmd);
    cmd.args([
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=8",
        "-o",
        if strict_host_key {
            "StrictHostKeyChecking=yes"
        } else {
            "StrictHostKeyChecking=no"
        },
        "-o",
        "LogLevel=ERROR",
        "-o",
        "ServerAliveInterval=15",
        "-o",
        "ServerAliveCountMax=4",
        "-p",
        &port.to_string(),
    ]);
    if let Some(key) = key.map(str::trim).filter(|k| !k.is_empty()) {
        cmd.args(["-i", key]);
    }
    cmd.arg(format!("{user}@{host}"));
    cmd
}

pub(crate) fn ssh_base_command(host: &str, port: u16, user: &str, key: Option<&str>) -> Command {
    ssh_base_command_with_policy(host, port, user, key, false)
}

pub(crate) fn known_host_token(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_owned()
    } else {
        format!("[{host}]:{port}")
    }
}

pub(crate) fn ensure_known_host(host: &str, port: u16) -> Result<(), String> {
    let token = known_host_token(host, port);
    let mut command = Command::new(find_binary("ssh-keygen"));
    crate::core::process::hide_console(&mut command);
    let output = command
        .args(["-F", &token])
        .output()
        .map_err(|_| String::from("无法确认目标主机身份，请检查本机 OpenSSH 配置后重试"))?;
    if output.status.success() && !output.stdout.is_empty() {
        return Ok(());
    }
    Err(format!(
        "目标主机 {token} 的 SSH 指纹尚未在本机确认。发送镜像仓库凭据前，请先用系统 SSH 连接并确认主机指纹，或改用离线镜像包。"
    ))
}

pub(crate) fn run_ssh_script(
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    script: &str,
) -> Result<Output, String> {
    run_ssh_script_with_timeout(
        host,
        port,
        user,
        key,
        script,
        std::time::Duration::from_secs(600),
    )
}

pub(crate) fn run_ssh_script_with_timeout(
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    script: &str,
    timeout: std::time::Duration,
) -> Result<Output, String> {
    run_ssh_script_with_policy(
        host,
        port,
        user,
        key,
        script,
        timeout,
        false,
    )
}

pub(crate) fn run_ssh_script_strict_with_timeout(
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    script: &str,
    timeout: std::time::Duration,
) -> Result<Output, String> {
    run_ssh_script_with_policy(
        host,
        port,
        user,
        key,
        script,
        timeout,
        true,
    )
}

fn run_ssh_script_with_policy(
    host: &str,
    port: u16,
    user: &str,
    key: Option<&str>,
    script: &str,
    timeout: std::time::Duration,
    strict_host_key: bool,
) -> Result<Output, String> {
    use crate::core::{process, shell};
    ensure_ssh_client()?;
    let resolved_key = resolve_existing_key(key.map(str::to_string), host)?;
    let mut cmd =
        ssh_base_command_with_policy(host, port, user, resolved_key.as_deref(), strict_host_key);
    cmd.arg(shell::BASH_STDIN);
    process::run(
        cmd,
        process::Input::Bytes(remote_programme(script)),
        process::Options {
            timeout,
            ..process::Options::default()
        },
    )
}

/// 所有远程脚本统一先加载 Docker 访问入口，脚本内部继续按普通命令书写。
fn remote_programme(script: &str) -> Vec<u8> {
    crate::core::shell::stdin_program(&format!(
        "{}\n{}",
        crate::commands::docker_setup::REMOTE_DOCKER_PREAMBLE,
        script
    ))
}

pub(crate) fn explain_ssh_failure(stderr: &str, key: Option<&str>) -> String {
    let raw = stderr.trim();
    let lower = raw.to_lowercase();

    if crate::commands::docker_setup::docker_socket_permission_denied(raw) {
        return String::from(
            "Docker 访问失败：当前 SSH 用户无权访问 Docker。请执行 sudo usermod -aG docker <用户名> 后重新登录，或为该用户配置免密 sudo docker。",
        );
    }

    let hint = if lower.contains("no route to host") {
        "无法路由到目标主机。请确认工作站与目标机在同一局域网，并在 macOS「系统设置 → 隐私与安全性 → 本地网络」中允许本应用访问本地网络。"
    } else if lower.contains("connection refused") {
        "目标主机可达，但 SSH 端口未监听或端口号填写错误。"
    } else if lower.contains("permission denied") {
        if key.is_some() {
            "认证被拒绝：目标机未授权当前密钥。请先配置免密登录，或手动把公钥追加到目标机 ~/.ssh/authorized_keys。"
        } else {
            "认证被拒绝：未找到可用私钥。请先配置免密 SSH 密钥。"
        }
    } else if lower.contains("timed out") {
        "连接超时：请检查网络连通性，以及目标机防火墙是否放行 SSH 端口。"
    } else if lower.contains("host key verification failed") {
        "目标主机指纹与本地 known_hosts 记录不一致。请执行 ssh-keygen -R <目标主机> 后重试。"
    } else if lower.contains("command not found: ssh") || lower.contains("ssh: command not found") {
        "系统未找到 ssh 命令，请确认 OpenSSH 客户端已安装。"
    } else if lower.contains("no such file or directory") {
        "目标机上不存在命令需要的文件或目录。请确认部署目录与实际安装目录一致，或先完成首次部署。"
    } else if lower.contains("command not found") {
        "目标机缺少执行部署所需的命令，请先确认目标机已安装 Docker 与 Compose。"
    } else {
        ""
    };

    if hint.is_empty() {
        if raw.is_empty() {
            "连接失败：SSH 未返回错误信息，请检查目标主机状态与网络。".to_string()
        } else {
            format!("连接失败: {raw}")
        }
    } else if raw.is_empty() {
        format!("连接失败：{hint}")
    } else {
        format!("连接失败：{hint}\n原始错误: {raw}")
    }
}

pub(crate) use crate::core::shell::quote as shell_quote;

/// Base64 编码在进程内完成：Windows 默认没有 `base64` 命令，
/// 依赖外部程序会让密码下发、文件上传在 Windows 上直接失败。
pub(crate) fn base64_encode(input: &str) -> Result<String, String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = u32::from(chunk[0]) << 16;
        let second = chunk.get(1).copied().map_or(0, |byte| u32::from(byte) << 8);
        let third = chunk.get(2).copied().map_or(0, u32::from);
        let combined = first | second | third;
        output.push(char::from(TABLE[((combined >> 18) & 0x3f) as usize]));
        output.push(char::from(TABLE[((combined >> 12) & 0x3f) as usize]));
        output.push(if chunk.len() > 1 {
            char::from(TABLE[((combined >> 6) & 0x3f) as usize])
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            char::from(TABLE[(combined & 0x3f) as usize])
        } else {
            '='
        });
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_client_and_keygen_are_detected() {
        ensure_ssh_client().unwrap();
        ensure_ssh_keygen().unwrap();
    }

    #[test]
    fn known_host_token_includes_non_default_port() {
        assert_eq!(known_host_token("host.example.com", 22), "host.example.com");
        assert_eq!(
            known_host_token("host.example.com", 2222),
            "[host.example.com]:2222"
        );
    }

    #[test]
    fn base64_encode_matches_standard_padding() {
        assert_eq!(base64_encode("").unwrap(), "");
        assert_eq!(base64_encode("f").unwrap(), "Zg==");
        assert_eq!(base64_encode("fo").unwrap(), "Zm8=");
        assert_eq!(base64_encode("foo").unwrap(), "Zm9v");
        assert_eq!(base64_encode("密码").unwrap(), "5a+G56CB");
    }

    #[test]
    fn docker_socket_permission_is_not_reported_as_ssh_auth_failure() {
        let message = explain_ssh_failure(
            "permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock",
            Some("/tmp/key"),
        );
        assert!(message.contains("无权访问 Docker"));
        assert!(!message.contains("目标机未授权当前密钥"));
    }

    #[cfg(unix)]
    #[test]
    fn ensure_key_permissions_tightens_broad_file_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "deploy-desktop-key-perm-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let key_file = dir.join("id_test");
        std::fs::write(&key_file, "dummy-key").unwrap();
        let mut perms = std::fs::metadata(&key_file).unwrap().permissions();
        perms.set_mode(0o644);
        std::fs::set_permissions(&key_file, perms).unwrap();

        ensure_key_permissions(key_file.to_str().unwrap()).unwrap();

        let after = std::fs::metadata(&key_file).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(after, 0o600);
    }
}
