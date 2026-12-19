//! Process spawning, environment wiring, secret redaction and build-error extraction.

use std::process::Stdio;

use thiserror::Error;
use tokio::process::Command;

use crate::tools::ToolEnv;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Error)]
pub enum CliError {
    #[error("couldn't start {program}: {source}")]
    Spawn {
        program: String,
        #[source]
        source: std::io::Error,
    },
    #[error("{message}")]
    Failed { message: String },
}

#[derive(Clone, Debug, Default)]
pub struct CommandOutput {
    pub success: bool,
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl ToolEnv {
    /// Builds an `aspire` command that always passes `--nologo --non-interactive` and kills the
    /// CLI child on drop. Detached AppHosts launched by `aspire start` live in their own process
    /// group and continue running after shutdown.
    pub fn aspire_command<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let mut cmd = Command::new(&self.aspire_bin);
        cmd.args(args);
        cmd.arg("--nologo");
        cmd.arg("--non-interactive");
        self.configure_command(&mut cmd);
        cmd.kill_on_drop(true);
        cmd
    }

    /// Builds a `dotnet` command wired with the discovered .NET 11 root and `PATH`.
    pub fn dotnet_command<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<std::ffi::OsStr>,
    {
        let mut cmd = Command::new(&self.dotnet_bin);
        cmd.args(args);
        self.configure_command(&mut cmd);
        cmd.kill_on_drop(true);
        cmd
    }

    fn configure_command(&self, cmd: &mut Command) {
        cmd.env("DOTNET_ROOT", &self.dotnet_root);
        cmd.env("PATH", &self.path_env);
        cmd.env("DOTNET_NOLOGO", "1");
        cmd.env("DOTNET_CLI_TELEMETRY_OPTOUT", "1");
        cmd.stdin(Stdio::null());
        hide_window(cmd);
    }
}

/// Configures a raw `Command` not to flash a console window on Windows.
pub fn hide_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Runs `cmd` to completion, capturing stdout and stderr as UTF-8.
pub async fn run_output(mut cmd: Command, program: &str) -> Result<CommandOutput, CliError> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let output = cmd.output().await.map_err(|source| CliError::Spawn { program: program.to_owned(), source })?;
    Ok(CommandOutput {
        success: output.status.success(),
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// Runs `cmd` and returns stdout on success, or a redacted, concise error message on failure.
pub async fn run_checked(cmd: Command, program: &str) -> Result<String, CliError> {
    let out = run_output(cmd, program).await?;
    if out.success {
        return Ok(out.stdout);
    }
    let detail = extract_build_errors(&out.stdout, &out.stderr);
    let message = if detail.is_empty() {
        match out.code {
            Some(code) => format!("{program} exited with code {code}"),
            None => format!("{program} exited unsuccessfully"),
        }
    } else {
        detail
    };
    Err(CliError::Failed { message })
}

/// Strips ANSI CSI/OSC escape sequences so compiler errors and version lines read cleanly.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    let mut prev_esc = false;
                    for ch in chars.by_ref() {
                        if ch == '\x07' || (prev_esc && ch == '\\') {
                            break;
                        }
                        prev_esc = ch == '\x1b';
                    }
                }
                _ => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Removes login tokens, API keys, passwords and connection-string secrets from text before it can
/// reach logs or error messages.
pub fn redact_secrets(input: &str) -> String {
    let mut result = redact_query_tokens(input);
    for key in [
        "x-api-key",
        "x-otlp-api-key",
        "password",
        "pwd",
        "apikey",
        "api_key",
        "primaryapikey",
        "browsertoken",
        "sharedaccesskey",
        "accountkey",
        "access_token",
        "token",
        "secret",
    ] {
        result = redact_after_key(&result, key);
    }
    result
}

fn redact_query_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &input[i..];
        let matched = ["?t=", "&t=", "?token=", "&token="]
            .iter()
            .find(|p| rest.len() >= p.len() && rest.as_bytes()[..p.len()].eq_ignore_ascii_case(p.as_bytes()));
        if let Some(prefix) = matched {
            out.push_str(&rest[..prefix.len()]);
            out.push_str("[redacted]");
            i += prefix.len();
            while i < bytes.len() && !matches!(bytes[i], b'&' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b')' | b'>' | b']') {
                i += 1;
            }
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn redact_after_key(input: &str, key: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;

    while let Some(rel) = lower[cursor..].find(key) {
        let after_key = cursor + rel + key.len();
        let mut i = after_key;
        // Allow JSON/quoted key forms such as `"password": "x"` or `'token': 'x'`.
        if matches!(bytes.get(i), Some(b'"' | b'\'')) {
            i += 1;
        }
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        if !matches!(bytes.get(i), Some(b'=' | b':')) {
            out.push_str(&input[cursor..after_key]);
            cursor = after_key;
            continue;
        }
        // Advance past `=` or `:` and any spaces before the value.
        i += 1;
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        out.push_str(&input[cursor..i]);

        match bytes.get(i).copied() {
            Some(quote @ (b'"' | b'\'')) => {
                out.push(quote as char);
                let val_begin = i + 1;
                let mut escaped = false;
                let mut closed_at = None;
                for (offset, ch) in input[val_begin..].char_indices() {
                    if escaped {
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == quote as char {
                        closed_at = Some(val_begin + offset);
                        break;
                    }
                }
                if let Some(close_pos) = closed_at {
                    if close_pos > val_begin {
                        out.push_str("[redacted]");
                    }
                    out.push(quote as char);
                    cursor = close_pos + 1;
                } else {
                    // Truncated quoted value: redact through end of line.
                    let eol = input[val_begin..].find(['\r', '\n']).map_or(input.len(), |off| val_begin + off);
                    if eol > val_begin {
                        out.push_str("[redacted]");
                    }
                    cursor = eol;
                }
            }
            Some(_) => {
                let val_begin = i;
                let end = input[val_begin..]
                    .char_indices()
                    .find(|&(_, ch)| matches!(ch, ';' | ',' | ' ' | '\t' | '\r' | '\n' | '"' | '\'' | ')' | '}' | ']'))
                    .map_or(input.len(), |(off, _)| val_begin + off);
                if end > val_begin {
                    out.push_str("[redacted]");
                }
                cursor = end;
            }
            None => {
                cursor = i;
            }
        }
    }

    out.push_str(&input[cursor..]);
    out
}

/// Extracts the most useful lines (compiler, MSBuild, NuGet or Aspire CLI errors) from command
/// output, redacting any secrets.
pub fn extract_build_errors(stdout: &str, stderr: &str) -> String {
    let cleaned_out = strip_ansi(stdout);
    let cleaned_err = strip_ansi(stderr);

    let mut errors: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, line: String| {
        if !line.is_empty() && !list.contains(&line) {
            list.push(line);
        }
    };

    for raw in cleaned_err.lines().chain(cleaned_out.lines()) {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if is_diagnostic_error_line(line) {
            push_unique(&mut errors, clean_error_line(line));
            if errors.len() >= 5 {
                break;
            }
        }
    }

    if errors.is_empty() {
        // Fall back to the first meaningful lines from stderr, then stdout.
        for raw in cleaned_err.lines().chain(cleaned_out.lines()) {
            let line = raw.trim();
            if line.is_empty() || is_noise_line(line) {
                continue;
            }
            push_unique(&mut errors, line.to_owned());
            if errors.len() >= 3 {
                break;
            }
        }
    }

    redact_secrets(&errors.join("\n"))
}

fn is_diagnostic_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.contains(": error ")
        || lower.starts_with("error ")
        || lower.contains("error cs")
        || lower.contains("error msb")
        || lower.contains("error nu")
        || lower.contains("error netsdk")
        || lower.contains("error rz")
        || lower.contains("error aspire")
        || line.starts_with("❌")
        || lower.starts_with("fatal:")
        || lower.starts_with("unhandled exception")
}

fn is_noise_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("determining projects to restore")
        || lower.starts_with("all projects are up-to-date")
        || lower.starts_with("time elapsed")
        || lower.starts_with("build failed.")
        || lower.starts_with("0 warning(s)")
        || lower.contains("warning(s)") && !lower.contains("error")
        || lower.starts_with("see logs at ")
        || line.starts_with("📄")
}

fn clean_error_line(line: &str) -> String {
    let trimmed = line.trim().trim_start_matches('❌').trim();
    // Drop trailing `[/path/to/Project.csproj]` MSBuild suffix so the error fits on one line.
    if let Some((before, bracketed)) = trimmed.rsplit_once(" [")
        && bracketed.ends_with(']')
        && (bracketed.contains(".csproj") || bracketed.contains(".fsproj") || bracketed.contains(".sln"))
    {
        return before.trim_end().to_owned();
    }
    trimmed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_api_keys_and_passwords() {
        let raw = "Docker ← active GET https://localhost:17143/login?t=abc123def&foo=1 x-api-key: secret999 password=hunter2;Host=db";
        let clean = redact_secrets(raw);
        assert!(clean.contains("Docker ← active"), "{clean}");
        assert!(!clean.contains("abc123def"), "{clean}");
        assert!(!clean.contains("secret999"), "{clean}");
        assert!(!clean.contains("hunter2"), "{clean}");
        assert!(clean.contains("foo=1"), "{clean}");
        assert!(clean.contains("Host=db"), "{clean}");
    }

    #[test]
    fn redacts_single_and_double_quoted_and_json_values_with_escaped_quotes() {
        let raw = r#"password="hunter\"2" pwd='it\'s secret' {"password": "json\"pass", "apiKey": "key←123", "host": "db"} {'token': 'tok\'val'}"#;
        let clean = redact_secrets(raw);
        for leaked in ["hunter", "it\\'s", "json", "key←123", "tok\\'val"] {
            assert!(!clean.contains(leaked), "leaked {leaked} in: {clean}");
        }
        assert!(clean.contains(r#"password="[redacted]""#), "{clean}");
        assert!(clean.contains("pwd='[redacted]'"), "{clean}");
        assert!(clean.contains(r#""password": "[redacted]""#), "{clean}");
        assert!(clean.contains(r#""apiKey": "[redacted]""#), "{clean}");
        assert!(clean.contains(r#""host": "db""#), "{clean}");
        assert!(clean.contains("'token': '[redacted]'"), "{clean}");
    }

    #[test]
    fn extracts_compiler_errors_and_strips_ansi_and_project_suffix() {
        let stdout = "\x1b[31mProgram.cs(12,5): error CS0103: The name 'builder' does not exist in the current context [/src/App/App.csproj]\x1b[0m\n\
                      Program.cs(12,5): error CS0103: The name 'builder' does not exist in the current context [/src/App/App.csproj]\n\
                      Build FAILED.\n    1 Error(s)\n";
        let extracted = extract_build_errors(stdout, "");
        assert_eq!(extracted, "Program.cs(12,5): error CS0103: The name 'builder' does not exist in the current context");
    }

    #[test]
    fn extracts_aspire_cli_error_without_log_path_noise() {
        let stderr = "❌ Template 'missing' was not found.\n📄 See logs at /tmp/cli.log\n";
        assert_eq!(extract_build_errors("", stderr), "Template 'missing' was not found.");
    }
}
