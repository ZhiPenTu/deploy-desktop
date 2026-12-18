//! 免密登录的初始化：生成或复用密钥，并把公钥写入目标主机的授权列表。

use std::fs;

use super::*;

pub(crate) fn setup_remote_ssh_key_blocking(
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    key_path: Option<String>,
) -> Result<SshTestResult, String> {
    ensure_ssh_keygen()?;
    let target_key = resolve_key_target(key_path, &host);

    let pub_key_path = format!("{}.pub", target_key);

    // 如果私钥不存在，自动生成 ED25519 密钥对
    if !Path::new(&target_key).is_file() {
        if let Some(parent) = Path::new(&target_key).parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut gen_command = Command::new(find_binary("ssh-keygen"));
        crate::core::process::hide_console(&mut gen_command);
        let comment_user = if user.trim().is_empty() {
            "deploy-cabin"
        } else {
            user.trim()
        };
        let gen_res = gen_command
            .args([
                "-t",
                "ed25519",
                "-N",
                "",
                "-f",
                &target_key,
                "-C",
                &format!("{}@{}", comment_user, host),
            ])
            .output();
        match gen_res {
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                return Err(format!(
                    "生成 SSH 密钥对失败: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                ));
            }
            Err(e) => return Err(format!("生成 SSH 密钥对失败: {}", e)),
        }
    }

    // 私钥已经可用时直接返回成功，避免重复下发
    if let Ok(result) =
        test_ssh_connection_blocking(host.clone(), port, user.clone(), Some(target_key.clone()))
    {
        if result.success {
            return Ok(SshTestResult {
                success: true,
                host,
                user,
                message: format!(
                    "当前密钥已可免密登录，无需重复部署。本地私钥: {}",
                    target_key
                ),
                latency_ms: result.latency_ms,
            });
        }
    }

    let pub_content = fs::read_to_string(&pub_key_path)
        .map_err(|e| format!("读取公钥文件 {} 失败: {}", pub_key_path, e))?
        .trim()
        .to_string();

    let remote_sh = remote_authorized_keys_script(&pub_content);
    let mut deploy_error = None;

    if let Some(pwd) = password.filter(|p| !p.is_empty()) {
        match deploy_public_key_with_password(&host, port, &user, &pwd, &remote_sh) {
            Ok(()) => {
                let verify = test_ssh_connection_blocking(
                    host.clone(),
                    port,
                    user.clone(),
                    Some(target_key.clone()),
                )?;
                if verify.success {
                    return Ok(SshTestResult {
                        success: true,
                        host,
                        user,
                        message: format!("公钥已部署并通过免密登录验证。本地私钥: {}", target_key),
                        latency_ms: verify.latency_ms,
                    });
                }
                deploy_error = Some(verify.message);
            }
            Err(e) => deploy_error = Some(e),
        }
    }

    Ok(SshTestResult {
        success: false,
        host,
        user,
        message: match deploy_error {
            Some(e) => format!(
                "自动下发公钥失败: {}\n请手动将以下公钥追加到远程的 ~/.ssh/authorized_keys:\n{}",
                e, pub_content
            ),
            None => format!(
                "未填写初始密码，无法自动下发公钥。请手动将以下公钥追加到远程的 ~/.ssh/authorized_keys:\n{}",
                pub_content
            ),
        },
        latency_ms: None,
    })
}

pub(crate) fn resolve_existing_key(
    custom: Option<String>,
    host: &str,
) -> Result<Option<String>, String> {
    if let Some(raw) = custom {
        if !raw.trim().is_empty() {
            let path = expand_tilde(&raw);
            if !Path::new(&path).is_file() {
                return Err(format!("指定的私钥文件不存在: {path}"));
            }
            ensure_key_permissions(&path)?;
            return Ok(Some(path));
        }
    }

    let host_specific = default_key_path(host);
    if Path::new(&host_specific).is_file() {
        ensure_key_permissions(&host_specific)?;
        return Ok(Some(host_specific));
    }

    if let Some(home) = dirs::home_dir() {
        for name in ["id_ed25519", "id_rsa"] {
            let candidate = home.join(".ssh").join(name);
            if candidate.is_file() {
                let path = candidate.to_string_lossy().to_string();
                ensure_key_permissions(&path)?;
                return Ok(Some(path));
            }
        }
    }

    Ok(None)
}

pub(crate) fn remote_authorized_keys_script(public_key: &str) -> String {
    format!(
        r#"set -e
umask 077
mkdir -p ~/.ssh
chmod 700 ~/.ssh
touch ~/.ssh/authorized_keys
chmod 600 ~/.ssh/authorized_keys
KEY={}
grep -qxF "$KEY" ~/.ssh/authorized_keys || printf '%s\n' "$KEY" >> ~/.ssh/authorized_keys
chmod 600 ~/.ssh/authorized_keys
echo KEY_INSTALLED
"#,
        shell_quote(public_key)
    )
}

struct PasswordAuthClient;

impl russh::client::Handler for PasswordAuthClient {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        _server_public_key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

async fn authenticate_with_password_or_kbdint(
    session: &mut russh::client::Handle<PasswordAuthClient>,
    user: &str,
    password: &str,
) -> Result<bool, String> {
    let auth_res = session
        .authenticate_password(user, password)
        .await
        .map_err(|error| format!("SSH 密码认证通信失败：{error}"))?;
    if auth_res.success() {
        return Ok(true);
    }

    let mut response = session
        .authenticate_keyboard_interactive_start(user, None)
        .await
        .map_err(|error| format!("SSH 交互认证通信失败：{error}"))?;

    for _ in 0..4 {
        match response {
            russh::client::KeyboardInteractiveAuthResponse::Success => return Ok(true),
            russh::client::KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            russh::client::KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers = prompts
                    .iter()
                    .map(|prompt| {
                        if prompt.prompt.is_empty() {
                            String::new()
                        } else {
                            password.to_string()
                        }
                    })
                    .collect();
                response = session
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|error| format!("SSH 交互认证响应失败：{error}"))?;
            }
        }
    }

    Ok(false)
}

async fn deploy_public_key_with_password_async(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    remote_script: &str,
) -> Result<(), String> {
    use std::sync::Arc;
    use std::time::Duration;

    let normalized_script = remote_script.replace("\r\n", "\n");
    let encoded = base64_encode(&normalized_script)?;
    let remote_command = format!("printf %s {encoded} | base64 -d | bash");

    let config = Arc::new(russh::client::Config {
        inactivity_timeout: Some(Duration::from_secs(20)),
        ..Default::default()
    });

    let mut session = tokio::time::timeout(
        Duration::from_secs(8),
        russh::client::connect(config, (host, port), PasswordAuthClient),
    )
    .await
    .map_err(|_| "连接超时：请检查网络连通性，以及目标机防火墙是否放行 SSH 端口。".to_string())?
    .map_err(|error| format!("无法连接目标主机 {host}:{port}：{error}"))?;

    let authenticated =
        authenticate_with_password_or_kbdint(&mut session, user, password).await?;
    if !authenticated {
        let _ = session
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
        return Err(
            "认证被拒绝：用户名或初始密码不正确，或目标主机未开启密码登录。".to_string(),
        );
    }

    let mut channel = session
        .channel_open_session()
        .await
        .map_err(|error| format!("打开 SSH 会话通道失败：{error}"))?;
    channel
        .exec(true, remote_command)
        .await
        .map_err(|error| format!("发送远程命令失败：{error}"))?;

    let mut exit_status: Option<u32> = None;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();

    while let Some(msg) = channel.wait().await {
        match msg {
            russh::ChannelMsg::Data { data } => stdout.extend_from_slice(&data),
            russh::ChannelMsg::ExtendedData { data, ext } if ext == 1 => {
                stderr.extend_from_slice(&data);
            }
            russh::ChannelMsg::ExitStatus {
                exit_status: code,
            } => {
                exit_status = Some(code);
            }
            _ => {}
        }
    }

    let _ = session
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;

    if exit_status == Some(0) {
        return Ok(());
    }

    let stderr_text = String::from_utf8_lossy(&stderr).trim().to_string();
    let stdout_text = String::from_utf8_lossy(&stdout).trim().to_string();
    if !stderr_text.is_empty() {
        Err(stderr_text)
    } else if !stdout_text.is_empty() {
        Err(stdout_text)
    } else if let Some(code) = exit_status {
        Err(format!("远程配置脚本执行失败（退出码 {code}）"))
    } else {
        Err("远程会话异常中断，未能确认公钥是否写入成功".to_string())
    }
}

pub(crate) fn deploy_public_key_with_password(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
    remote_script: &str,
) -> Result<(), String> {
    let future = async {
        tokio::time::timeout(
            std::time::Duration::from_secs(25),
            deploy_public_key_with_password_async(host, port, user, password, remote_script),
        )
        .await
        .map_err(|_| "密码登录或公钥下发超时，请检查目标主机响应状态。".to_string())?
    };

    match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle.block_on(future),
        Err(_) => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| format!("初始化异步运行时失败：{error}"))?;
            runtime.block_on(future)
        }
    }
}
