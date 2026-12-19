//! Runs `docker compose` CLI actions for Compose projects and streams output as progress.

use std::path::Path;
use std::process::Stdio;

use innovate_core::message::ComposeAction;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::mpsc;

use crate::operations::OpGuard;
use crate::process;

/// Builds the argument list for `docker compose`.
///
/// Passes `-p <project>`, each `-f <file>` and `--project-directory <working_dir>` when the
/// configuration files exist on disk. For `stop`, `restart` and `down`, omits `-f` and
/// `--project-directory` if the files are gone so Compose can still act on the project's
/// containers directly.
pub fn build_compose_args(
    project: &str,
    config_files: &[String],
    working_dir: &str,
    action: ComposeAction,
    file_exists: impl Fn(&str) -> bool,
    dir_exists: impl Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    let project = project.trim();
    if project.is_empty() {
        return Err("No Compose project name was provided.".to_owned());
    }

    let mut args = vec!["compose".to_owned(), "-p".to_owned(), project.to_owned()];
    let non_empty_files: Vec<&str> = config_files.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    let all_files_exist = !non_empty_files.is_empty() && non_empty_files.iter().all(|f| file_exists(f));
    let working_dir = working_dir.trim();
    let has_dir = !working_dir.is_empty() && dir_exists(working_dir);

    match action {
        ComposeAction::Up => {
            if !non_empty_files.is_empty() {
                let missing: Vec<&str> = non_empty_files.iter().copied().filter(|f| !file_exists(f)).collect();
                if !missing.is_empty() {
                    return Err(format!("Compose configuration file not found: {}.", missing[0]));
                }
                for file in &non_empty_files {
                    args.push("-f".to_owned());
                    args.push((*file).to_owned());
                }
            } else if !has_dir {
                return Err("Compose configuration files aren't available on disk to start this project.".to_owned());
            }
            if has_dir {
                args.push("--project-directory".to_owned());
                args.push(working_dir.to_owned());
            }
            args.push("up".to_owned());
            args.push("-d".to_owned());
        }
        ComposeAction::Stop | ComposeAction::Restart | ComposeAction::Down => {
            if all_files_exist {
                for file in &non_empty_files {
                    args.push("-f".to_owned());
                    args.push((*file).to_owned());
                }
                if has_dir {
                    args.push("--project-directory".to_owned());
                    args.push(working_dir.to_owned());
                }
            }
            let verb = match action {
                ComposeAction::Stop => "stop",
                ComposeAction::Restart => "restart",
                ComposeAction::Down => "down",
                ComposeAction::Up => unreachable!(),
            };
            args.push(verb.to_owned());
        }
    }

    Ok(args)
}

pub async fn run_compose(
    project: String,
    config_files: Vec<String>,
    working_dir: String,
    action: ComposeAction,
    endpoint: Option<String>,
    guard: OpGuard,
) {
    let res = run_compose_inner(&project, &config_files, &working_dir, action, endpoint.as_deref(), &guard).await;
    guard.finish(res);
}

/// Configures the child `docker compose` process to talk to the exact engine Innovate connected to.
///
/// Clears `DOCKER_CONTEXT` whenever `DOCKER_HOST` is set so an inherited context cannot override
/// the selected endpoint.
fn configure_engine_env(cmd: &mut tokio::process::Command, endpoint: Option<&str>) {
    if let Some(ep) = endpoint.filter(|s| !s.is_empty()) {
        cmd.env_remove("DOCKER_CONTEXT").env("DOCKER_HOST", ep);
    }
}

async fn run_compose_inner(
    project: &str,
    config_files: &[String],
    working_dir: &str,
    action: ComposeAction,
    endpoint: Option<&str>,
    guard: &OpGuard,
) -> Result<Option<String>, String> {
    let args = build_compose_args(project, config_files, working_dir, action, |f| Path::new(f).is_file(), |d| Path::new(d).is_dir())?;

    let mut cmd = process::command("docker");
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    configure_engine_env(&mut cmd, endpoint);

    let mut child = cmd.spawn().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            "The docker CLI wasn't found on PATH. Install Docker to manage Compose projects.".to_owned()
        } else {
            format!("Couldn't start docker compose: {err}.")
        }
    })?;

    let (line_tx, mut line_rx) = mpsc::unbounded_channel::<String>();

    let stdout_task = child.stdout.take().map(|out| tokio::spawn(read_lines(out, line_tx.clone())));
    let stderr_task = child.stderr.take().map(|err| tokio::spawn(read_lines(err, line_tx.clone())));
    drop(line_tx);

    let mut last_line = String::new();
    while let Some(line) = line_rx.recv().await {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            last_line = trimmed.to_owned();
            guard.progress(None, trimmed);
        }
    }

    if let Some(t) = stdout_task {
        let _ = t.await;
    }
    if let Some(t) = stderr_task {
        let _ = t.await;
    }

    let status = child.wait().await.map_err(|err| format!("Couldn't wait for docker compose: {err}."))?;
    if status.success() {
        Ok(None)
    } else if !last_line.is_empty() {
        Err(last_line)
    } else {
        let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "unknown".into());
        Err(format!("docker compose exited with status {code}."))
    }
}

async fn read_lines(reader: impl AsyncRead + Unpin, tx: mpsc::UnboundedSender<String>) {
    let mut buf_reader = BufReader::new(reader);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match buf_reader.read_until(b'\n', &mut raw).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                while matches!(raw.last(), Some(b'\n' | b'\r')) {
                    raw.pop();
                }
                let line = String::from_utf8_lossy(&raw).into_owned();
                if tx.send(line).is_err() {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_project_files_and_directory_when_present() {
        let files = vec!["/srv/app/compose.yml".into(), "/srv/app/override.yml".into()];
        let args = build_compose_args("shop", &files, "/srv/app", ComposeAction::Up, |_| true, |_| true).expect("valid args");
        assert_eq!(
            args,
            vec![
                "compose",
                "-p",
                "shop",
                "-f",
                "/srv/app/compose.yml",
                "-f",
                "/srv/app/override.yml",
                "--project-directory",
                "/srv/app",
                "up",
                "-d",
            ]
        );
    }

    #[test]
    fn omits_missing_config_files_for_stop_restart_and_down() {
        let files = vec!["/gone/compose.yml".into()];
        for (action, verb) in [(ComposeAction::Stop, "stop"), (ComposeAction::Restart, "restart"), (ComposeAction::Down, "down")] {
            let args = build_compose_args("blog", &files, "/gone", action, |_| false, |_| false).expect("should still work");
            assert_eq!(args, vec!["compose", "-p", "blog", verb]);
        }
    }

    #[test]
    fn up_fails_cleanly_when_config_files_are_missing() {
        let files = vec!["/gone/compose.yml".into()];
        let err = build_compose_args("blog", &files, "/gone", ComposeAction::Up, |_| false, |_| false).expect_err("up needs compose files");
        assert!(err.contains("/gone/compose.yml"));
    }

    #[test]
    fn engine_env_clears_docker_context_when_setting_docker_host() {
        use std::ffi::OsStr;

        let mut cmd = tokio::process::Command::new("docker");
        configure_engine_env(&mut cmd, Some("unix:///var/run/docker.sock"));
        let envs: Vec<(&OsStr, Option<&OsStr>)> = cmd.as_std().get_envs().collect();
        assert!(envs.contains(&(OsStr::new("DOCKER_HOST"), Some(OsStr::new("unix:///var/run/docker.sock")))));
        assert!(envs.contains(&(OsStr::new("DOCKER_CONTEXT"), None)));

        let mut untouched = tokio::process::Command::new("docker");
        configure_engine_env(&mut untouched, None);
        assert_eq!(untouched.as_std().get_envs().count(), 0);
    }
}
