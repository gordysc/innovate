//! Scaffolding a new Aspire project and retargeting every generated project to .NET 11.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use innovate_core::aspire::REQUIRED_DOTNET_MAJOR;

use crate::cli::{CliError, run_checked};
use crate::tools::ToolEnv;

const TARGET_TFM: &str = "net11.0";
const SKIP_DIRS: &[&str] = &["bin", "obj", "node_modules", ".git"];

/// Runs `aspire new` and retargets all generated files to `net11.0`.
pub async fn create_project(tools: &ToolEnv, template: &str, name: &str, folder: &str) -> Result<PathBuf, CliError> {
    let template = template.trim();
    let name = name.trim();
    let folder = folder.trim();

    if template.is_empty() {
        return Err(CliError::Failed { message: "Choose a template before creating a project.".into() });
    }
    if name.is_empty() {
        return Err(CliError::Failed { message: "Enter a project name.".into() });
    }
    if folder.is_empty() {
        return Err(CliError::Failed { message: "Choose a folder for the new project.".into() });
    }

    let dest = resolve_output_dir(Path::new(folder), name);
    let dest_str = dest.to_string_lossy().into_owned();
    let cmd = tools.aspire_command(["new", template, "--name", name, "--output", &dest_str, "--suppress-agent-init"]);
    run_checked(cmd, "aspire new").await?;

    let sdk_version = tools.sdk_version.clone();
    let retarget_dir = dest.clone();
    tokio::task::spawn_blocking(move || retarget_directory(&retarget_dir, &sdk_version))
        .await
        .map_err(|e| CliError::Failed { message: format!("Retargeting task failed: {e}") })?
        .map_err(|e| CliError::Failed { message: format!("Project created, but retargeting to {TARGET_TFM} failed: {e}") })?;

    Ok(dest)
}

fn resolve_output_dir(folder: &Path, name: &str) -> PathBuf {
    let already_named =
        folder.file_name().and_then(|n| n.to_str()).is_some_and(|n| if cfg!(windows) { n.eq_ignore_ascii_case(name) } else { n == name });
    if already_named { folder.to_path_buf() } else { folder.join(name) }
}

/// Walks `dir` without following symlinks and retargets any MSBuild project/props files,
/// single-file `apphost.cs`, and `global.json` to `net11.0` / the active .NET 11+ SDK.
pub fn retarget_directory(dir: &Path, sdk_version: &str) -> io::Result<usize> {
    let mut changed = 0;
    walk_retarget(dir, sdk_version, &mut changed)?;
    Ok(changed)
}

fn walk_retarget(dir: &Path, sdk_version: &str, changed: &mut usize) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        // Never follow file or directory symlinks so retargeting cannot alter files outside the new project.
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if !SKIP_DIRS.iter().any(|s| name_str.eq_ignore_ascii_case(s)) {
                walk_retarget(&path, sdk_version, changed)?;
            }
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let lower = name_str.to_ascii_lowercase();
        if lower.ends_with(".csproj") || lower.ends_with(".fsproj") || lower.ends_with(".props") || lower.ends_with(".targets") {
            let original = fs::read_to_string(&path)?;
            let updated = retarget_msbuild_xml(&original);
            if updated != original {
                fs::write(&path, updated)?;
                *changed += 1;
            }
        } else if lower == "apphost.cs" {
            let original = fs::read_to_string(&path)?;
            let updated = retarget_file_based_apphost(&original);
            if updated != original {
                fs::write(&path, updated)?;
                *changed += 1;
            }
        } else if lower == "global.json" {
            let original = fs::read_to_string(&path)?;
            let updated = retarget_global_json(&original, sdk_version);
            if updated != original {
                fs::write(&path, updated)?;
                *changed += 1;
            }
        }
    }
    Ok(())
}

/// Replaces `<TargetFramework>` and `<TargetFrameworks>` values targeting an unsupported .NET major
/// version with `net11.0`, preserving any platform suffix (such as `-windows`).
pub fn retarget_msbuild_xml(xml: &str) -> String {
    let once = rewrite_tag(xml, "TargetFramework", |inner| retarget_tfm(inner.trim()));
    rewrite_tag(&once, "TargetFrameworks", |inner| {
        let mut out: Vec<String> = Vec::new();
        for part in inner.split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mapped = retarget_tfm(trimmed);
            if !out.contains(&mapped) {
                out.push(mapped);
            }
        }
        out.join(";")
    })
}

fn rewrite_tag(input: &str, tag: &str, transform: impl Fn(&str) -> String) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let lower_open = open.to_ascii_lowercase();
    let lower_close = close.to_ascii_lowercase();

    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;

    while cursor < input.len() {
        let lower_rest = input[cursor..].to_ascii_lowercase();
        let Some(rel_open) = lower_rest.find(&lower_open) else {
            out.push_str(&input[cursor..]);
            break;
        };
        let open_pos = cursor + rel_open;
        let after_name = open_pos + open.len();
        let next_byte = input.as_bytes().get(after_name).copied();
        // Ensure `<TargetFramework` doesn't match `<TargetFrameworks`.
        if !matches!(next_byte, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n')) {
            out.push_str(&input[cursor..after_name]);
            cursor = after_name;
            continue;
        }
        let Some(rel_gt) = input[after_name..].find('>') else {
            out.push_str(&input[cursor..]);
            break;
        };
        let content_start = after_name + rel_gt + 1;
        let lower_after = input[content_start..].to_ascii_lowercase();
        let Some(rel_close) = lower_after.find(&lower_close) else {
            out.push_str(&input[cursor..]);
            break;
        };
        let content_end = content_start + rel_close;
        let close_end = content_end + close.len();

        out.push_str(&input[cursor..content_start]);
        out.push_str(&transform(&input[content_start..content_end]));
        out.push_str(&input[content_end..close_end]);
        cursor = close_end;
    }

    out
}

/// Retargets a single TFM such as `netX.Y` (when major < 11) to `net11.0`, preserving any `-os`
/// suffix. Leaves already-supported TFMs (`net11.0`+) and MSBuild expressions (`$(...)`) intact.
pub fn retarget_tfm(tfm: &str) -> String {
    let trimmed = tfm.trim();
    let lower = trimmed.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("net") else {
        return trimmed.to_owned();
    };
    let (ver_part, suffix) = match rest.find('-') {
        Some(idx) => (&rest[..idx], &trimmed[3 + idx..]),
        None => (rest, ""),
    };
    let Some((major_str, minor_str)) = ver_part.split_once('.') else {
        return trimmed.to_owned();
    };
    let (Ok(major), Ok(_minor)) = (major_str.parse::<u32>(), minor_str.parse::<u32>()) else {
        return trimmed.to_owned();
    };
    if major >= REQUIRED_DOTNET_MAJOR {
        return trimmed.to_owned();
    }
    format!("{TARGET_TFM}{suffix}")
}

/// Retargets any `#:property TargetFramework=...` directive in a file-based `apphost.cs`.
pub fn retarget_file_based_apphost(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for chunk in source.split_inclusive('\n') {
        let (line, ending) = match chunk.strip_suffix("\r\n") {
            Some(l) => (l, "\r\n"),
            None => match chunk.strip_suffix('\n') {
                Some(l) => (l, "\n"),
                None => (chunk, ""),
            },
        };
        if let Some(rest) = line.trim_start().strip_prefix("#:property")
            && let Some((lhs, rhs)) = rest.split_once('=')
            && lhs.trim().eq_ignore_ascii_case("TargetFramework")
        {
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            out.push_str(indent);
            out.push_str("#:property TargetFramework=");
            out.push_str(&retarget_tfm(rhs));
            out.push_str(ending);
        } else {
            out.push_str(chunk);
        }
    }
    out
}

/// Updates an older `"sdk": { "version": "..." }` pin in `global.json` to `sdk_version`.
pub fn retarget_global_json(text: &str, sdk_version: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(text) else {
        return text.to_owned();
    };
    let Some(sdk) = val.get_mut("sdk").and_then(serde_json::Value::as_object_mut) else {
        return text.to_owned();
    };
    let needs_update = sdk
        .get("version")
        .and_then(serde_json::Value::as_str)
        .and_then(|v| v.split('.').next()?.parse::<u32>().ok())
        .is_some_and(|major| major < REQUIRED_DOTNET_MAJOR);
    if !needs_update {
        return text.to_owned();
    }
    sdk.insert("version".into(), serde_json::Value::String(sdk_version.to_owned()));
    serde_json::to_string_pretty(&val).map(|s| format!("{s}\n")).unwrap_or_else(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retargets_single_and_multi_target_frameworks() {
        let prev = format!("net{}.0", REQUIRED_DOTNET_MAJOR - 1);
        let csproj = format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup>\n    <TargetFramework>{prev}</TargetFramework>\n  </PropertyGroup>\n</Project>\n"
        );
        let updated = retarget_msbuild_xml(&csproj);
        assert!(updated.contains("<TargetFramework>net11.0</TargetFramework>"), "{updated}");

        let multi = format!("<PropertyGroup><TargetFrameworks>{prev};{prev}-windows;net11.0</TargetFrameworks></PropertyGroup>");
        let updated_multi = retarget_msbuild_xml(&multi);
        assert_eq!(updated_multi, "<PropertyGroup><TargetFrameworks>net11.0;net11.0-windows</TargetFrameworks></PropertyGroup>");
    }

    #[test]
    fn leaves_supported_and_variable_tfms_untouched() {
        let csproj =
            "<PropertyGroup><TargetFramework>net12.0</TargetFramework><TargetFramework>$(DefaultTfm)</TargetFramework></PropertyGroup>";
        assert_eq!(retarget_msbuild_xml(csproj), csproj);
    }

    #[test]
    fn retargets_file_based_apphost_and_global_json() {
        let prev_major = REQUIRED_DOTNET_MAJOR - 1;
        let cs = format!("#:sdk Aspire.AppHost.Sdk@17.0.2\n#:property TargetFramework=net{prev_major}.0\nbuilder.Build().Run();\n");
        let updated_cs = retarget_file_based_apphost(&cs);
        assert!(updated_cs.contains("#:property TargetFramework=net11.0\n"), "{updated_cs}");

        let gj = format!("{{\n  \"sdk\": {{\n    \"version\": \"{prev_major}.0.100\"\n  }}\n}}\n");
        let updated_gj = retarget_global_json(&gj, "11.0.101");
        assert!(updated_gj.contains("\"11.0.101\""), "{updated_gj}");
    }

    #[test]
    fn retargets_directory_tree_and_skips_bin_obj() {
        let dir = tempfile::tempdir().expect("tempdir");
        let prev = format!("net{}.0", REQUIRED_DOTNET_MAJOR - 1);
        let project = dir.path().join("App/App.csproj");
        fs::create_dir_all(project.parent().expect("parent")).expect("mkdir");
        fs::write(&project, format!("<Project><PropertyGroup><TargetFramework>{prev}</TargetFramework></PropertyGroup></Project>"))
            .expect("write");

        let obj = dir.path().join("App/obj/Gen.props");
        fs::create_dir_all(obj.parent().expect("parent")).expect("mkdir");
        fs::write(&obj, format!("<Project><PropertyGroup><TargetFramework>{prev}</TargetFramework></PropertyGroup></Project>"))
            .expect("write");

        let count = retarget_directory(dir.path(), "11.0.101").expect("retarget");
        assert_eq!(count, 1);
        assert!(fs::read_to_string(&project).expect("read").contains("net11.0"));
        assert!(fs::read_to_string(&obj).expect("read").contains(&prev));
    }

    #[cfg(unix)]
    #[test]
    fn retarget_never_follows_file_or_directory_symlinks() {
        let outside = tempfile::tempdir().expect("outside");
        let project_root = tempfile::tempdir().expect("project");
        let prev = format!("net{}.0", REQUIRED_DOTNET_MAJOR - 1);
        let original = format!("<Project><PropertyGroup><TargetFramework>{prev}</TargetFramework></PropertyGroup></Project>");

        let outside_proj = outside.path().join("External.csproj");
        fs::write(&outside_proj, &original).expect("write outside proj");
        let outside_global = outside.path().join("global.json");
        let original_global = format!(r#"{{"sdk":{{"version":"{}.0.100"}}}}"#, REQUIRED_DOTNET_MAJOR - 1);
        fs::write(&outside_global, &original_global).expect("write outside global");

        let inside_proj = project_root.path().join("App.csproj");
        fs::write(&inside_proj, &original).expect("write inside proj");

        std::os::unix::fs::symlink(&outside_proj, project_root.path().join("Linked.csproj")).expect("file symlink");
        std::os::unix::fs::symlink(outside.path(), project_root.path().join("LinkedDir")).expect("dir symlink");

        let count = retarget_directory(project_root.path(), "11.0.101").expect("retarget");
        assert_eq!(count, 1);
        assert!(fs::read_to_string(&inside_proj).expect("read inside").contains("net11.0"));
        assert_eq!(fs::read_to_string(&outside_proj).expect("read outside proj"), original);
        assert_eq!(fs::read_to_string(&outside_global).expect("read outside global"), original_global);
    }
}
