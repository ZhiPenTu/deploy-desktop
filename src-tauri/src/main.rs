// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
  if let Ok(password) = std::env::var("DEPLOY_SSH_ASKPASS_PASSWORD") {
    use std::io::Write;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(password.as_bytes());
    let _ = stdout.write_all(b"\n");
    let _ = stdout.flush();
    return;
  }
  app_lib::run();
}
