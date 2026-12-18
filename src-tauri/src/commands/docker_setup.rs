use serde::Serialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use crate::core::process::{self, Input, Options};

/// 远程脚本共用的 Docker 访问入口：统一处理权限探测与免密 sudo 降级。
/// 静态脚本，不拼接任何外部输入；由 `remote_ssh::client` 注入到 SSH 脚本。
pub(crate) const REMOTE_DOCKER_PREAMBLE: &str = include_str!("../../../shell/docker.sh");

#[derive(Debug, Serialize)]
pub struct DockerInstallation {
    pub os: String,
    pub installed: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FixDockerPermissionResult {
    pub ready_now: bool,
    pub message: String,
}

#[tauri::command]
pub async fn fix_local_docker_permission(
    sudo_password: Option<String>,
) -> Result<FixDockerPermissionResult, String> {
    super::blocking::run(move || fix_local_docker_permission_blocking(sudo_password)).await
}

#[tauri::command]
pub async fn check_docker_installation() -> Result<DockerInstallation, String> {
    super::blocking::run(move || {
        let os = std::env::consts::OS;
        let (_, markers) = current_docker_locations();
        inspect_installation(os, find_docker_binary().as_deref(), &markers)
    })
    .await
}

#[tauri::command]
pub async fn open_docker_installation() -> Result<(), String> {
    super::blocking::run(move || {
        let url = installation_url(std::env::consts::OS)?;
        #[cfg(target_os = "macos")]
        let mut command = Command::new("open");
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut command = Command::new("rundll32.exe");
            command.arg("url.dll,FileProtocolHandler");
            command
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut command = Command::new("xdg-open");
        command.arg(url);
        let output = run_docker_check(command, Duration::from_secs(10))
            .map_err(|_| "无法打开 Docker 官方安装页面，请检查默认浏览器后重试。".to_string())?;
        if !output.status.success() {
            return Err("无法打开 Docker 官方安装页面，请检查默认浏览器后重试。".to_string());
        }
        Ok(())
    })
    .await
}

fn installation_url(os: &str) -> Result<&'static str, String> {
    match os {
        "windows" => Ok("https://docs.docker.com/desktop/setup/install/windows-install/"),
        "macos" => Ok("https://docs.docker.com/desktop/setup/install/mac-install/"),
        "linux" => Ok("https://docs.docker.com/engine/install/"),
        _ => Err("当前系统暂不支持安装引导，请前往 Docker 官网查看安装要求。".to_string()),
    }
}

fn docker_locations(
    os: &str,
    home: Option<&Path>,
    program_files: Option<&Path>,
    local_app_data: Option<&Path>,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut binaries = Vec::new();
    let mut markers = Vec::new();
    if os == "windows" {
        let mut roots = Vec::new();
        if let Some(root) = program_files {
            roots.push(root.join("Docker/Docker"));
        }
        if let Some(root) = local_app_data {
            roots.push(root.join("Programs/DockerDesktop"));
            roots.push(root.join("Programs/Docker/Docker"));
            roots.push(root.join("Docker"));
        }
        for root in roots {
            binaries.push(root.join("resources/bin/docker.exe"));
            markers.push(root.join("Docker Desktop.exe"));
        }
    } else {
        for directory in ["/usr/bin", "/bin", "/usr/local/bin", "/opt/homebrew/bin"] {
            binaries.push(Path::new(directory).join("docker"));
        }
        if let Some(home) = home {
            binaries.push(home.join(".docker/bin/docker"));
        }
        if os == "macos" {
            let mut roots = vec![PathBuf::from("/Applications/Docker.app")];
            if let Some(home) = home {
                roots.push(home.join("Applications/Docker.app"));
                binaries.push(home.join(".orbstack/bin/docker"));
                markers.push(home.join("Applications/OrbStack.app/Contents/Info.plist"));
            }
            for root in roots {
                binaries.push(root.join("Contents/Resources/bin/docker"));
                markers.push(root.join("Contents/Info.plist"));
            }
            binaries.push(PathBuf::from(
                "/Applications/OrbStack.app/Contents/MacOS/xbin/docker",
            ));
            markers.push(PathBuf::from(
                "/Applications/OrbStack.app/Contents/Info.plist",
            ));
        } else if os == "linux" {
            binaries.push(PathBuf::from("/opt/docker-desktop/bin/docker"));
            markers.push(PathBuf::from("/opt/docker-desktop/bin/com.docker.backend"));
        }
    }
    (binaries, markers)
}

fn current_docker_locations() -> (Vec<PathBuf>, Vec<PathBuf>) {
    docker_locations(
        std::env::consts::OS,
        dirs::home_dir().as_deref(),
        std::env::var_os("ProgramW6432")
            .or_else(|| std::env::var_os("ProgramFiles"))
            .map(PathBuf::from)
            .as_deref(),
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .as_deref(),
    )
}

pub(crate) fn find_docker_binary() -> Option<PathBuf> {
    let (mut binaries, _) = current_docker_locations();
    if let Some(path) = std::env::var_os("PATH") {
        let name = if cfg!(windows) {
            "docker.exe"
        } else {
            "docker"
        };
        binaries.extend(std::env::split_paths(&path).map(|directory| directory.join(name)));
    }
    binaries.into_iter().find(|path| path.is_file())
}

/// Docker 桌面版把凭据助手放在应用资源目录或用户目录中；
/// GUI 进程继承到的 PATH 往往不含这些目录，导致 `docker pull` 找不到
/// `docker-credential-*`。子进程统一使用补全后的 PATH。
fn docker_path_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(binary) = find_docker_binary() {
        if let Some(parent) = binary.parent() {
            paths.push(parent.to_path_buf());
        }
    }
    for directory in [
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/usr/bin",
        "/bin",
        "/snap/bin",
        "/opt/docker-desktop/bin",
    ] {
        paths.push(PathBuf::from(directory));
    }
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".docker/bin"));
        paths.push(home.join(".orbstack/bin"));
        #[cfg(target_os = "macos")]
        {
            paths.push(home.join("Applications/Docker.app/Contents/Resources/bin"));
            paths.push(home.join("Applications/OrbStack.app/Contents/MacOS/xbin"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        paths.push(PathBuf::from(
            "/Applications/Docker.app/Contents/Resources/bin",
        ));
        paths.push(PathBuf::from(
            "/Applications/OrbStack.app/Contents/MacOS/xbin",
        ));
    }
    #[cfg(target_os = "windows")]
    {
        for variable in ["ProgramW6432", "ProgramFiles", "LOCALAPPDATA"] {
            if let Some(root) = std::env::var_os(variable) {
                let root = PathBuf::from(root);
                paths.push(root.join("Docker/Docker/resources/bin"));
                paths.push(root.join("Programs/Docker/Docker/resources/bin"));
                paths.push(root.join("Programs/DockerDesktop/resources/bin"));
            }
        }
        if let Some(home) = dirs::home_dir() {
            paths.push(home.join(".docker/bin"));
        }
    }
    paths.extend(
        std::env::var_os("PATH")
            .map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
            .unwrap_or_default(),
    );
    let mut seen = std::collections::HashSet::new();
    paths.retain(|path| path.is_dir() && seen.insert(path.clone()));
    paths
}

pub(crate) fn docker_path_env() -> Option<OsString> {
    let paths = docker_path_candidates();
    if paths.is_empty() {
        None
    } else {
        std::env::join_paths(paths).ok()
    }
}

#[cfg(target_os = "linux")]
const LOCAL_DOCKER_MODE_UNKNOWN: u8 = 0;
#[cfg(target_os = "linux")]
const LOCAL_DOCKER_MODE_DIRECT: u8 = 1;
#[cfg(target_os = "linux")]
const LOCAL_DOCKER_MODE_SUDO: u8 = 2;
#[cfg(target_os = "linux")]
const LOCAL_DOCKER_MODE_SUDO_PRESERVE_ENV: u8 = 3;

#[cfg(target_os = "linux")]
static LOCAL_DOCKER_SUDO_MODE: AtomicU8 = AtomicU8::new(LOCAL_DOCKER_MODE_UNKNOWN);

#[cfg(target_os = "linux")]
pub(crate) fn reset_local_docker_sudo_cache() {
    LOCAL_DOCKER_SUDO_MODE.store(LOCAL_DOCKER_MODE_UNKNOWN, Ordering::SeqCst);
}

#[cfg(target_os = "linux")]
fn local_docker_sudo_mode(binary: &Path) -> u8 {
    let cached = LOCAL_DOCKER_SUDO_MODE.load(Ordering::SeqCst);
    if cached != LOCAL_DOCKER_MODE_UNKNOWN {
        return cached;
    }

    let mut direct = Command::new(binary);
    direct.arg("info");
    if let Ok(output) = run_docker_check(direct, Duration::from_secs(5)) {
        if output.status.success() {
            LOCAL_DOCKER_SUDO_MODE.store(LOCAL_DOCKER_MODE_DIRECT, Ordering::SeqCst);
            return LOCAL_DOCKER_MODE_DIRECT;
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        if docker_socket_permission_denied(&stderr) {
            let mut preserve_probe = Command::new("sudo");
            preserve_probe
                .args(["-n", "--preserve-env=DOCKER_CONFIG,DOCKER_HOST,DOCKER_CONTEXT"])
                .arg(binary)
                .arg("info");
            if let Ok(out) = run_docker_check(preserve_probe, Duration::from_secs(5)) {
                if out.status.success() {
                    LOCAL_DOCKER_SUDO_MODE
                        .store(LOCAL_DOCKER_MODE_SUDO_PRESERVE_ENV, Ordering::SeqCst);
                    return LOCAL_DOCKER_MODE_SUDO_PRESERVE_ENV;
                }
            }
            let mut sudo_probe = Command::new("sudo");
            sudo_probe.args(["-n"]).arg(binary).arg("info");
            if let Ok(sudo_out) = run_docker_check(sudo_probe, Duration::from_secs(5)) {
                if sudo_out.status.success() {
                    LOCAL_DOCKER_SUDO_MODE.store(LOCAL_DOCKER_MODE_SUDO, Ordering::SeqCst);
                    return LOCAL_DOCKER_MODE_SUDO;
                }
            }
        }
    }
    LOCAL_DOCKER_MODE_DIRECT
}

#[cfg(target_os = "linux")]
fn build_linux_docker_command(binary: &Path, probe_binary: &Path) -> Command {
    match local_docker_sudo_mode(probe_binary) {
        LOCAL_DOCKER_MODE_SUDO_PRESERVE_ENV => {
            let mut cmd = Command::new("sudo");
            cmd.args(["-n", "--preserve-env=DOCKER_CONFIG,DOCKER_HOST,DOCKER_CONTEXT"])
                .arg(binary);
            cmd
        }
        LOCAL_DOCKER_MODE_SUDO => {
            let mut cmd = Command::new("sudo");
            cmd.arg("-n").arg(binary);
            cmd
        }
        _ => Command::new(binary),
    }
}

pub(crate) fn docker_command() -> Command {
    let binary = find_docker_binary().unwrap_or_else(|| {
        PathBuf::from(if cfg!(windows) {
            "docker.exe"
        } else {
            "docker"
        })
    });
    #[cfg(target_os = "linux")]
    let mut command = build_linux_docker_command(&binary, &binary);
    #[cfg(not(target_os = "linux"))]
    let mut command = Command::new(binary);
    process::hide_console(&mut command);
    if let Some(path) = docker_path_env() {
        command.env("PATH", path);
    }
    command
}

fn compose_binary_candidates() -> Vec<PathBuf> {
    let name = if cfg!(windows) {
        "docker-compose.exe"
    } else {
        "docker-compose"
    };
    let mut candidates = Vec::new();
    if let Some(directory) = find_docker_binary()
        .and_then(|binary| binary.parent().map(Path::to_path_buf))
    {
        candidates.push(directory.join(name));
    }
    for directory in ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/bin"] {
        candidates.push(Path::new(directory).join(name));
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|directory| directory.join(name)));
    }
    candidates
}

/// 独立的 `docker-compose` 二进制（旧版 Compose）。优先使用 `docker compose` 插件，
/// 这里只在插件不可用时作为回退入口，同样补齐凭据助手所需的 PATH。
pub(crate) fn docker_compose_command() -> Command {
    let binary = compose_binary_candidates()
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            PathBuf::from(if cfg!(windows) {
                "docker-compose.exe"
            } else {
                "docker-compose"
            })
        });
    #[cfg(target_os = "linux")]
    let mut command = {
        let docker_bin = find_docker_binary().unwrap_or_else(|| PathBuf::from("docker"));
        build_linux_docker_command(&binary, &docker_bin)
    };
    #[cfg(not(target_os = "linux"))]
    let mut command = Command::new(binary);
    process::hide_console(&mut command);
    if let Some(path) = docker_path_env() {
        command.env("PATH", path);
    }
    command
}

#[cfg(any(target_os = "linux", test))]
fn validate_linux_username(user: &str) -> Result<&str, String> {
    let trimmed = user.trim();
    if trimmed.is_empty() {
        return Err("无法识别当前系统用户名，请检查登录环境后重试。".to_string());
    }
    if trimmed == "root" {
        return Err("当前已是管理员账户，无需调整 Docker 用户组权限。".to_string());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("当前系统用户名包含特殊字符，无法自动配置权限。".to_string());
    }
    Ok(trimmed)
}

#[cfg(any(target_os = "linux", test))]
fn validate_sudoers_binary_path(path: &Path) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| "Docker 可执行文件路径无法识别，无法自动配置权限。".to_string())?;
    if !text.starts_with('/') {
        return Err("Docker 可执行文件路径不是绝对路径，无法自动配置权限。".to_string());
    }
    if text.chars().any(|c| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | ':' | '=' | '\\' | '"' | '\'' | ';' | '\n' | '\r' | '*' | '?' | '[' | ']' | '!' | '#'
            )
    }) {
        return Err("Docker 可执行文件路径包含特殊字符，无法自动配置权限。".to_string());
    }
    Ok(text.to_string())
}

#[cfg(any(target_os = "linux", test))]
fn build_docker_sudoers_rule(
    user: &str,
    docker_bin: &Path,
    compose_bin: Option<&Path>,
) -> Result<String, String> {
    let safe_user = validate_linux_username(user)?;
    let mut bins = vec![validate_sudoers_binary_path(docker_bin)?];
    if let Some(compose) = compose_bin {
        if let Ok(path) = validate_sudoers_binary_path(compose) {
            if !bins.contains(&path) {
                bins.push(path);
            }
        }
    }
    Ok(format!(
        "Defaults:{safe_user} env_keep += \"DOCKER_CONFIG DOCKER_HOST DOCKER_CONTEXT\"\n{safe_user} ALL=(root) NOPASSWD: {}\n",
        bins.join(", ")
    ))
}

#[cfg(not(target_os = "linux"))]
fn fix_local_docker_permission_blocking(
    _sudo_password: Option<String>,
) -> Result<FixDockerPermissionResult, String> {
    Err("当前系统无需执行 Linux Docker 用户组修复，请检查 Docker Desktop 运行状态和系统权限设置。".to_string())
}

#[cfg(target_os = "linux")]
fn is_root_owned_safe_binary(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(canonical) = std::fs::canonicalize(path) else {
        return false;
    };
    let Ok(meta) = std::fs::metadata(&canonical) else {
        return false;
    };
    meta.is_file() && meta.uid() == 0 && (meta.mode() & 0o022) == 0
}

#[cfg(target_os = "linux")]
fn current_linux_username() -> Result<String, String> {
    if let Ok(output) = Command::new("id").arg("-un").output() {
        if output.status.success() {
            let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !name.is_empty() {
                return Ok(name);
            }
        }
    }
    if let Ok(user) = std::env::var("USER").or_else(|_| std::env::var("LOGNAME")) {
        let trimmed = user.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    Err("无法获取当前系统用户名，请检查登录环境后重试。".to_string())
}

#[cfg(target_os = "linux")]
fn fix_local_docker_permission_blocking(
    sudo_password: Option<String>,
) -> Result<FixDockerPermissionResult, String> {
    let username = current_linux_username()?;
    let safe_user = validate_linux_username(&username)?.to_string();
    let docker_bin = find_docker_binary()
        .ok_or_else(|| "未检测到本机 Docker，请先安装 Docker 后再调整权限。".to_string())?;
    let compose_bin = compose_binary_candidates()
        .into_iter()
        .find(|path| path.is_file() && is_root_owned_safe_binary(path));
    // 仅当 docker 二进制属主为 root 且不可被普通用户写时，才写入最小 NOPASSWD 规则。
    let sudoers_rule = if is_root_owned_safe_binary(&docker_bin) {
        build_docker_sudoers_rule(&safe_user, &docker_bin, compose_bin.as_deref())?
    } else {
        String::new()
    };

    let nopasswd = Command::new("sudo")
        .args(["-n", "true"])
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);

    let password = sudo_password
        .map(|p| p.trim_end_matches(['\r', '\n']).to_string())
        .filter(|p| !p.is_empty());

    if !nopasswd && password.is_none() {
        return Err("需要输入当前用户的登录密码以获取管理员权限。".to_string());
    }

    // 静态脚本：加入 docker 组，并在 visudo 校验通过时写入仅限 docker 二进制的最小免密规则。
    const FIX_SCRIPT: &str = r#"set -e
PATH="/usr/sbin:/sbin:/usr/local/sbin:$PATH"
export PATH
USER_NAME="$1"
RULE_CONTENT="$2"
if command -v groupadd >/dev/null 2>&1; then
  groupadd -f docker >/dev/null 2>&1 || true
fi
usermod -aG docker "$USER_NAME"
if [ -n "$RULE_CONTENT" ] && [ -d /etc/sudoers.d ] && command -v visudo >/dev/null 2>&1; then
  TMP_FILE="$(mktemp /tmp/deploy-desktop-sudoers.XXXXXX)"
  trap 'rm -f "$TMP_FILE"' EXIT
  printf '%s' "$RULE_CONTENT" > "$TMP_FILE"
  chmod 0440 "$TMP_FILE"
  if visudo -cf "$TMP_FILE" >/dev/null 2>&1; then
    mv -f "$TMP_FILE" /etc/sudoers.d/deploy-desktop-docker
    chmod 0440 /etc/sudoers.d/deploy-desktop-docker
  fi
fi
"#;

    let mut command = Command::new("sudo");
    if nopasswd {
        command.arg("-n");
    } else {
        command.args(["-S", "-p", ""]);
    }
    command.args(["/bin/sh", "-c", FIX_SCRIPT, "deploy-docker-perm", &safe_user, &sudoers_rule]);

    let input = match password {
        Some(pass) if !nopasswd => Input::Bytes(format!("{pass}\n").into_bytes()),
        _ => Input::Bytes(Vec::new()),
    };

    let output = process::run(
        command,
        input,
        Options {
            timeout: Duration::from_secs(30),
            max_output: 64 * 1024,
        },
    )
    .map_err(|_| "执行权限修复超时或失败，请确认系统已安装 sudo 并重试。".to_string())?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
        if stderr.contains("incorrect password")
            || stderr.contains("try again")
            || stderr.contains("authentication failure")
            || stderr.contains("sorry")
            || stderr.contains("密码")
        {
            return Err("管理员密码验证失败，请确认输入的是当前用户的正确登录密码。".to_string());
        }
        if stderr.contains("not in the sudoers") || stderr.contains("不在 sudoers") {
            return Err(format!(
                "当前用户（{safe_user}）没有管理员（sudo）权限，请联系系统管理员将其加入 sudo 或 docker 用户组。"
            ));
        }
        return Err("修复本机 Docker 权限失败，请确认当前用户具备管理员权限后重试。".to_string());
    }

    reset_local_docker_sudo_cache();
    let mut verify_cmd = docker_command();
    verify_cmd.arg("info");
    let ready_now = run_docker_check(verify_cmd, Duration::from_secs(5))
        .map(|out| out.status.success())
        .unwrap_or(false);

    log::info!(
        target: "env",
        "本机 Docker 权限修复完成（用户 {}，立即可用：{}）",
        safe_user,
        ready_now
    );

    if ready_now {
        Ok(FixDockerPermissionResult {
            ready_now: true,
            message: "已授予当前用户 Docker 访问权限，无需重新登录，可立即继续操作。".to_string(),
        })
    } else {
        Ok(FixDockerPermissionResult {
            ready_now: false,
            message: "已将当前用户加入 docker 用户组，请注销系统并重新登录后生效。".to_string(),
        })
    }
}

/// 判断错误输出是否为 Docker socket 权限不足，避免把文件权限问题误判为 Docker 权限。
pub(crate) fn docker_socket_permission_denied(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    (lower.contains("permission denied")
        && (lower.contains("docker.sock")
            || lower.contains("docker daemon")
            || lower.contains("docker_engine")))
        || (lower.contains("access is denied") && lower.contains("docker_engine"))
}

/// 把 Docker CLI 的常见失败翻译成用户可执行的提示；未识别时返回 None。
pub(crate) fn docker_failure_hint(stderr: &str) -> Option<&'static str> {
    if docker_socket_permission_denied(stderr) {
        return Some(
            "当前用户无权访问 Docker。请把用户加入 docker 用户组后重新登录，或在系统设置中允许本应用访问 Docker。",
        );
    }
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("cannot connect to the docker daemon")
        || lower.contains("is the docker daemon running")
        || lower.contains("error during connect")
    {
        return Some("无法连接 Docker 服务，请先启动 Docker Desktop 或 Docker 服务后重试。");
    }
    if lower.contains("docker: command not found")
        || lower.contains("docker: not found")
        || (lower.contains("no such file or directory") && lower.contains("docker"))
    {
        return Some("未找到 Docker 命令，请先安装 Docker 并确认已加入 PATH。");
    }
    None
}

fn inspect_installation(
    os: &str,
    binary: Option<&Path>,
    markers: &[PathBuf],
) -> Result<DockerInstallation, String> {
    let mut installation = DockerInstallation {
        os: os.to_string(),
        installed: markers.iter().any(|path| path.is_file()),
        version: None,
    };
    if let Some(binary) = binary {
        let mut command = Command::new(binary);
        command.arg("--version");
        let output = run_docker_check(command, Duration::from_secs(5)).map_err(|_| {
            "无法确认 Docker 安装状态，请检查 Docker 是否可运行后重新检测。".to_string()
        })?;
        if !output.status.success() {
            return Err(
                "检测到 Docker，但无法读取版本。请检查 Docker 安装后重新检测。".to_string(),
            );
        }
        installation.installed = true;
        let version = String::from_utf8_lossy(&output.stdout).trim().to_string();
        installation.version = if version.is_empty() {
            None
        } else {
            Some(version)
        };
    }
    Ok(installation)
}

fn run_docker_check(
    mut command: Command,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    process::hide_console(&mut command);
    process::run(
        command,
        Input::Bytes(Vec::new()),
        Options {
            timeout,
            max_output: 8192,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn docker_path_keeps_helper_directories_and_existing_entries() {
        let path = docker_path_env().expect("PATH should be available");
        let directories: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert!(directories.iter().any(|directory| {
            directory == Path::new("/usr/local/bin")
                || directory == Path::new("/opt/homebrew/bin")
                || directory == Path::new("/usr/bin")
        }));
        for directory in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .filter(|directory| directory.is_dir())
        {
            assert!(directories.contains(&directory));
        }
    }

    #[test]
    fn installation_guides_match_the_operating_system() {
        assert!(installation_url("windows")
            .unwrap()
            .ends_with("/windows-install/"));
        assert!(installation_url("macos")
            .unwrap()
            .ends_with("/mac-install/"));
        assert_eq!(
            installation_url("linux").unwrap(),
            "https://docs.docker.com/engine/install/"
        );
        assert!(installation_url("unsupported").is_err());
    }

    #[test]
    fn desktop_locations_cover_system_and_user_installations_without_path() {
        let home = Path::new("user");
        let program_files = Path::new("program-files");
        let local_app_data = Path::new("local-app-data");
        let (binaries, markers) = docker_locations(
            "windows",
            Some(home),
            Some(program_files),
            Some(local_app_data),
        );
        assert!(binaries.contains(&program_files.join("Docker/Docker/resources/bin/docker.exe")));
        assert!(binaries
            .contains(&local_app_data.join("Programs/DockerDesktop/resources/bin/docker.exe")));
        assert!(markers.contains(&program_files.join("Docker/Docker/Docker Desktop.exe")));
        let (binaries, markers) = docker_locations("macos", Some(home), None, None);
        assert!(binaries.contains(&PathBuf::from(
            "/Applications/Docker.app/Contents/Resources/bin/docker"
        )));
        assert!(binaries.contains(&home.join(".docker/bin/docker")));
        assert!(binaries.contains(&home.join(".orbstack/bin/docker")));
        assert!(binaries.contains(&PathBuf::from(
            "/Applications/OrbStack.app/Contents/MacOS/xbin/docker"
        )));
        assert!(markers.contains(&home.join("Applications/Docker.app/Contents/Info.plist")));
        assert!(markers.contains(&home.join("Applications/OrbStack.app/Contents/Info.plist")));
        let (binaries, _) = docker_locations("linux", Some(home), None, None);
        assert!(binaries.contains(&PathBuf::from("/usr/bin/docker")));
        assert!(binaries.contains(&PathBuf::from("/opt/docker-desktop/bin/docker")));
    }

    #[test]
    fn missing_docker_is_reported_on_each_platform() {
        for os in ["windows", "linux", "macos"] {
            let installation = inspect_installation(os, None, &[]).unwrap();
            assert_eq!(installation.os, os);
            assert!(!installation.installed);
            assert!(installation.version.is_none());
        }
    }

    #[test]
    fn docker_failure_hint_maps_permission_and_daemon_errors() {
        assert!(docker_failure_hint(
            "permission denied while trying to connect to the Docker daemon socket"
        )
        .unwrap()
        .contains("docker 用户组"));
        assert!(docker_failure_hint("Cannot connect to the Docker daemon at unix:///var/run/docker.sock")
            .unwrap()
            .contains("启动 Docker"));
        assert!(docker_failure_hint("some unrelated error").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_prefers_direct_docker_access() {
        let directory = mock_runner_dir("direct");
        write_script(&directory.join("docker"), "echo \"RUN:$*\"");
        let output = run_remote_preamble(&directory, "docker ps");
        std::fs::remove_dir_all(&directory).ok();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("RUN:ps"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_falls_back_to_passwordless_sudo() {
        let directory = mock_runner_dir("sudo");
        write_script(
            &directory.join("docker"),
            "if [ \"$1\" = info ] && [ \"${DEPLOY_TEST_ROOT:-0}\" != 1 ]; then\n  echo 'permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock' >&2\n  exit 1\nfi\necho \"RUN:$*\"",
        );
        write_script(
            &directory.join("sudo"),
            "while [ \"$1\" = -n ] || [ \"$1\" = -E ]; do shift; done\necho \"SUDO:$*\"\nexport DEPLOY_TEST_ROOT=1\nexec \"$@\"",
        );
        let output = run_remote_preamble_with_fallback_path(&directory, "docker ps");
        std::fs::remove_dir_all(&directory).ok();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("RUN:ps"));
        assert!(String::from_utf8_lossy(&output.stdout).contains("DOCKER_CONFIG="));
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_does_not_fall_back_when_daemon_is_unreachable() {
        let directory = mock_runner_dir("unreachable");
        write_script(
            &directory.join("docker"),
            "echo 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock' >&2\nexit 1",
        );
        write_script(&directory.join("sudo"), "echo SUDO-CALLED\nexit 0");
        let output = run_remote_preamble_with_fallback_path(&directory, "docker ps");
        std::fs::remove_dir_all(&directory).ok();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("SUDO-CALLED"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Docker 权限不足"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_does_not_switch_daemons_for_rootless_socket() {
        let directory = mock_runner_dir("rootless");
        write_script(
            &directory.join("docker"),
            "echo 'permission denied while trying to connect to the Docker daemon socket at unix:///run/user/1000/docker.sock' >&2\nexit 1",
        );
        write_script(&directory.join("sudo"), "echo SUDO-CALLED\nexit 0");
        let output = run_remote_preamble_with_fallback_path(&directory, "docker ps");
        std::fs::remove_dir_all(&directory).ok();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("SUDO-CALLED"));
        assert!(String::from_utf8_lossy(&output.stderr).contains("Docker 权限不足"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_passes_docker_config_to_sudo() {
        let directory = mock_runner_dir("sudo-env");
        write_script(
            &directory.join("docker"),
            "if [ \"$1\" = info ] && [ \"${DEPLOY_TEST_ROOT:-0}\" != 1 ]; then\n  echo 'permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock' >&2\n  exit 1\nfi\necho \"RUN:$*\"",
        );
        write_script(
            &directory.join("sudo"),
            "while [ \"$1\" = -n ] || [ \"$1\" = -E ]; do shift; done\necho \"SUDO:$*\"\nexport DEPLOY_TEST_ROOT=1\nexec \"$@\"",
        );
        let output = run_remote_preamble_with_fallback_path(
            &directory,
            "DOCKER_CONFIG=/tmp/deploy-test\nexport DOCKER_CONFIG\ndocker ps",
        );
        std::fs::remove_dir_all(&directory).ok();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("DOCKER_CONFIG=/tmp/deploy-test"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_explains_missing_socket_permission() {
        let directory = mock_runner_dir("denied");
        write_script(
            &directory.join("docker"),
            "echo 'permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock' >&2\nexit 1",
        );
        write_script(&directory.join("sudo"), "exit 1");
        let output = run_remote_preamble_with_fallback_path(&directory, "docker ps");
        std::fs::remove_dir_all(&directory).ok();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Docker 权限不足"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_keeps_version_working_without_socket_permission() {
        let directory = mock_runner_dir("version");
        write_script(
            &directory.join("docker"),
            "if [ \"$1\" = --version ]; then\n  echo 'Docker version 27.0.0'\n  exit 0\nfi\necho 'permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock' >&2\nexit 1",
        );
        write_script(&directory.join("sudo"), "exit 1");
        let output = run_remote_preamble_with_fallback_path(&directory, "docker --version");
        std::fs::remove_dir_all(&directory).ok();
        assert!(output.status.success());
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Docker version 27.0.0"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("Docker 权限不足"));
    }

    #[cfg(unix)]
    #[test]
    fn remote_preamble_does_not_shadow_missing_docker() {
        let directory = mock_runner_dir("missing");
        let output = run_remote_preamble(
            &directory,
            "if command -v docker >/dev/null 2>&1; then echo FOUND; else echo MISSING; fi",
        );
        std::fs::remove_dir_all(&directory).ok();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("MISSING"));
    }

    #[test]
    fn installed_desktop_is_not_missing_when_cli_setup_is_incomplete() {
        let marker = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(
            inspect_installation("macos", None, &[marker])
                .unwrap()
                .installed
        );
    }

    #[cfg(unix)]
    #[test]
    fn installation_check_does_not_require_a_running_daemon() {
        let binary = mock_docker(
            "if [ \"$1\" = --version ]; then echo 'Docker version 27.0.0'; else exit 29; fi",
        );
        let installation = inspect_installation("linux", Some(&binary), &[]).unwrap();
        std::fs::remove_dir_all(binary.parent().unwrap()).unwrap();
        assert!(installation.installed);
        assert_eq!(
            installation.version.as_deref(),
            Some("Docker version 27.0.0")
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_version_check_is_not_reported_as_missing_docker() {
        let binary = mock_docker("exit 1");
        let result = inspect_installation("linux", Some(&binary), &[]);
        std::fs::remove_dir_all(binary.parent().unwrap()).unwrap();
        assert!(result.unwrap_err().contains("无法读取版本"));
    }

    #[cfg(unix)]
    fn mock_runner_dir(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "docker-runner-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[cfg(unix)]
    fn write_script(path: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[cfg(unix)]
    fn run_remote_preamble(path: &Path, script: &str) -> std::process::Output {
        run_remote_preamble_with_path(path, script, false)
    }

    #[cfg(unix)]
    fn run_remote_preamble_with_fallback_path(path: &Path, script: &str) -> std::process::Output {
        run_remote_preamble_with_path(path, script, true)
    }

    #[cfg(unix)]
    fn run_remote_preamble_with_path(
        path: &Path,
        script: &str,
        keep_system_path: bool,
    ) -> std::process::Output {
        let search_path = if keep_system_path {
            std::env::join_paths(
                std::iter::once(path.to_path_buf()).chain(
                    std::env::var_os("PATH")
                        .map(|value| std::env::split_paths(&value).collect::<Vec<_>>())
                        .unwrap_or_default(),
                ),
            )
            .unwrap()
        } else {
            path.as_os_str().to_owned()
        };
        let mut command = Command::new("/bin/bash");
        command.args(["--noprofile", "--norc", "-s", "--"]);
        command.env("PATH", search_path);
        process::run(
            command,
            Input::Bytes(format!("{REMOTE_DOCKER_PREAMBLE}\n{script}\n").into_bytes()),
            Options {
                timeout: Duration::from_secs(20),
                max_output: 64 * 1024,
            },
        )
        .unwrap()
    }

    #[cfg(unix)]
    fn mock_docker(script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!(
            "docker-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let binary = directory.join("docker");
        std::fs::write(&binary, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        binary
    }

    #[test]
    fn build_docker_sudoers_rule_validates_user_and_paths() {
        let rule = build_docker_sudoers_rule(
            "tietong",
            Path::new("/usr/bin/docker"),
            Some(Path::new("/usr/local/bin/docker-compose")),
        )
        .unwrap();
        assert!(rule.contains("Defaults:tietong env_keep += \"DOCKER_CONFIG DOCKER_HOST DOCKER_CONTEXT\""));
        assert!(rule.contains("tietong ALL=(root) NOPASSWD: /usr/bin/docker, /usr/local/bin/docker-compose"));

        assert!(build_docker_sudoers_rule("root", Path::new("/usr/bin/docker"), None).is_err());
        assert!(build_docker_sudoers_rule("bad user", Path::new("/usr/bin/docker"), None).is_err());
        assert!(build_docker_sudoers_rule("tietong", Path::new("docker"), None).is_err());
        assert!(build_docker_sudoers_rule("tietong", Path::new("/usr/bin/doc,ker"), None).is_err());
        assert!(build_docker_sudoers_rule("tietong", Path::new("/usr/bin/docker*"), None).is_err());
    }
}
