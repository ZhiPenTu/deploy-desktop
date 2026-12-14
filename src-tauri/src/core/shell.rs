//! Bash code and data boundary. Templates are static, values use positional arguments.
pub const BASH_STDIN: &str = "bash --noprofile --norc -s --";

pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn normalize_lf(script: &str) -> String {
    script.replace("\r\n", "\n")
}

pub fn script(body: &str, args: &[&str]) -> Result<String, String> {
    if body.contains('\0') || args.iter().any(|arg| arg.contains('\0')) {
        return Err("执行参数包含无效字符，请检查部署配置".to_string());
    }
    let body = normalize_lf(body);
    let args = args
        .iter()
        .map(|arg| quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    Ok(format!("set -euo pipefail\nset -- {args}\n{body}\n"))
}

/// Bulk data owns stdin, so the static transfer program is passed via -c.
pub fn command(script: &str) -> String {
    format!("bash --noprofile --norc -c {}", quote(&normalize_lf(script)))
}

/// Bash parses the entire compound command before any child can consume stdin.
pub fn stdin_program(script: &str) -> Vec<u8> {
    let normalized = normalize_lf(script);
    format!("{{\n{normalized}\n}}\n").into_bytes()
}

/// Execute an existing script with argv; never invoke a local shell to join arguments.
pub fn file_command(binary: &str, path: &str) -> std::process::Command {
    let mut command = std::process::Command::new(binary);
    command.args(["--noprofile", "--norc", "--", path]);
    command
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::core::process::{self, Input, Options};
    #[test]
    fn positional_values_are_literal_and_children_cannot_consume_script() {
        let values = ["", "a'b", "$(exit 7)", "`exit 8`", "a\nb", "-n"];
        let body = script("cat >/dev/null\nprintf '%s\\0' \"$@\"", &values).unwrap();
        let mut command = std::process::Command::new("bash");
        command.args(["--noprofile", "--norc", "-s", "--"]);
        let output = process::run(
            command,
            Input::Bytes(stdin_program(&body)),
            Options::default(),
        )
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let mut expected = values.join("\0").into_bytes();
        expected.push(0);
        assert_eq!(output.stdout, expected);
        assert!(script("true", &["bad\0value"]).is_err());
    }

    #[test]
    fn crlf_in_remote_scripts_is_normalized_to_lf() {
        let crlf_script = "deploy_docker_sudo() {\r\n  printf 'ok'\r\n}\r\ndeploy_docker_sudo\r\n";
        let program = stdin_program(crlf_script);
        assert!(!program.contains(&b'\r'));
        assert!(!command(crlf_script).contains('\r'));
        assert!(!script(crlf_script, &["a"]).unwrap().contains('\r'));

        let mut cmd = std::process::Command::new("bash");
        cmd.args(["--noprofile", "--norc", "-s", "--"]);
        let output = process::run(cmd, Input::Bytes(program), Options::default()).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "ok");
    }
}
