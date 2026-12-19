//! Recursive discovery of Aspire AppHost projects and single-file `apphost.cs` files.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &["bin", "obj", "node_modules", ".git"];
const MAX_CSPROJ_BYTES: u64 = 512 * 1024;

/// Finds all Aspire AppHosts under `folder`, skipping build/VCS directories and symlink loops.
pub fn discover(folder: &Path) -> io::Result<Vec<String>> {
    if !folder.exists() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("folder '{}' does not exist", folder.display())));
    }
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
    let mut found: Vec<String> = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    walk(folder, &mut visited_dirs, &mut seen_files, &mut found);
    found.sort();
    Ok(found)
}

fn walk(dir: &Path, visited_dirs: &mut HashSet<PathBuf>, seen_files: &mut HashSet<PathBuf>, found: &mut Vec<String>) {
    let canonical_dir = match fs::canonicalize(dir) {
        Ok(c) => c,
        Err(_) => return,
    };
    if !visited_dirs.insert(canonical_dir) {
        return;
    }

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    let mut subdirs: Vec<PathBuf> = Vec::new();
    let mut csprojs: Vec<PathBuf> = Vec::new();
    let mut apphost_cs: Vec<PathBuf> = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();

        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };

        if meta.is_dir() {
            if !should_skip_dir(&name) {
                subdirs.push(path);
            }
            continue;
        }

        if !meta.is_file() {
            continue;
        }

        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".csproj") {
            csprojs.push(path);
        } else if lower == "apphost.cs" {
            apphost_cs.push(path);
        }
    }

    let has_csproj = !csprojs.is_empty();
    for path in csprojs {
        if is_apphost_csproj_path(&path) || csproj_file_is_apphost(&path) {
            record(&path, seen_files, found);
        }
    }

    // A project-based AppHost often has an `AppHost.cs` beside its `.csproj`. Only treat
    // `apphost.cs` as a single-file AppHost when there is no `.csproj` in the same folder.
    if !has_csproj {
        for path in apphost_cs {
            record(&path, seen_files, found);
        }
    }

    subdirs.sort();
    for subdir in subdirs {
        walk(&subdir, visited_dirs, seen_files, found);
    }
}

fn record(path: &Path, seen_files: &mut HashSet<PathBuf>, found: &mut Vec<String>) {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if seen_files.insert(canonical.clone()) {
        found.push(canonical.to_string_lossy().into_owned());
    }
}

fn should_skip_dir(name: &str) -> bool {
    SKIP_DIRS.iter().any(|skip| name.eq_ignore_ascii_case(skip))
}

fn is_apphost_csproj_path(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().ends_with(".apphost.csproj"))
}

fn csproj_file_is_apphost(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() > MAX_CSPROJ_BYTES {
        return false;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    csproj_marks_apphost(&text)
}

/// Checks whether `.csproj` XML declares an Aspire AppHost via `<IsAspireHost>`,
/// `Aspire.AppHost.Sdk` or `Aspire.Hosting.AppHost`.
pub fn csproj_marks_apphost(xml: &str) -> bool {
    let lower = xml.to_ascii_lowercase();
    if lower.contains("aspire.apphost.sdk") || lower.contains("aspire.hosting.apphost") {
        return true;
    }
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("<isaspirehost") {
        rest = &rest[pos + "<isaspirehost".len()..];
        let Some(gt) = rest.find('>') else {
            break;
        };
        rest = &rest[gt + 1..];
        if let Some(end) = rest.find("</isaspirehost>")
            && rest[..end].trim() == "true"
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_all_apphost_shapes_and_skips_build_dirs() {
        let root = tempfile::tempdir().expect("tempdir");

        // 1. Named *.AppHost.csproj with a sibling AppHost.cs (should find only the csproj).
        let shop = root.path().join("Shop/Shop.AppHost");
        fs::create_dir_all(&shop).expect("mkdir");
        fs::write(shop.join("Shop.AppHost.csproj"), "<Project Sdk=\"Microsoft.NET.Sdk\"></Project>").expect("write");
        fs::write(shop.join("AppHost.cs"), "var builder = DistributedApplication.CreateBuilder(args);").expect("write");

        // 2. Non-standard name with IsAspireHost=true.
        let custom = root.path().join("Custom");
        fs::create_dir_all(&custom).expect("mkdir");
        fs::write(
            custom.join("Orchestrator.csproj"),
            "<Project><PropertyGroup><IsAspireHost> true </IsAspireHost></PropertyGroup></Project>",
        )
        .expect("write");

        // 3. Non-standard name with Aspire.AppHost.Sdk.
        let sdk_host = root.path().join("SdkHost");
        fs::create_dir_all(&sdk_host).expect("mkdir");
        fs::write(sdk_host.join("Host.csproj"), "<Project Sdk=\"Aspire.AppHost.Sdk/17.0.2\"></Project>").expect("write");

        // 4. Single-file apphost.cs (no csproj in folder).
        let single = root.path().join("Lab");
        fs::create_dir_all(&single).expect("mkdir");
        fs::write(single.join("apphost.cs"), "#:sdk Aspire.AppHost.Sdk@17.0.2\n").expect("write");

        // 5. Regular non-AppHost project.
        let api = root.path().join("Shop/Shop.Api");
        fs::create_dir_all(&api).expect("mkdir");
        fs::write(api.join("Shop.Api.csproj"), "<Project Sdk=\"Microsoft.NET.Sdk.Web\"></Project>").expect("write");

        // 6. Ignored directories: bin, obj, node_modules, .git.
        for ignored in ["bin", "obj", "node_modules", ".git"] {
            let dir = root.path().join(ignored);
            fs::create_dir_all(&dir).expect("mkdir");
            fs::write(dir.join("Ignored.AppHost.csproj"), "<Project></Project>").expect("write");
        }

        let found = discover(root.path()).expect("discover");
        let names: Vec<_> = found.iter().map(|p| Path::new(p).file_name().expect("filename").to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 4, "found: {found:?}");
        assert!(names.contains(&"Shop.AppHost.csproj".to_owned()));
        assert!(names.contains(&"Orchestrator.csproj".to_owned()));
        assert!(names.contains(&"Host.csproj".to_owned()));
        assert!(names.contains(&"apphost.cs".to_owned()));
    }

    #[cfg(unix)]
    #[test]
    fn survives_symlink_loops() {
        let root = tempfile::tempdir().expect("tempdir");
        let sub = root.path().join("a");
        fs::create_dir_all(&sub).expect("mkdir");
        fs::write(sub.join("apphost.cs"), "#:sdk Aspire.AppHost.Sdk@17.0.2\n").expect("write");
        std::os::unix::fs::symlink(root.path(), sub.join("loop")).expect("symlink");

        let found = discover(root.path()).expect("discover");
        assert_eq!(found.len(), 1);
    }
}
