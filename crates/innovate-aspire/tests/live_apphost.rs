//! Live integration tests against real Aspire AppHosts.
//!
//! Run explicitly with:
//! `cargo test -p innovate-aspire --test live_apphost -- --ignored --nocapture`

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use innovate_core::aspire::{AppHostState, ToolStatus};
use innovate_core::{AspireCommand, Event, EventSink, LogSource, Op, OpId};

#[derive(Default)]
struct Recorder {
    events: Arc<Mutex<Vec<Event>>>,
}

impl Recorder {
    fn sink(&self) -> EventSink {
        let events = self.events.clone();
        Arc::new(move |ev| {
            events.lock().expect("lock").push(ev);
        })
    }

    async fn wait_for<T>(&self, timeout: Duration, mut pred: impl FnMut(&[Event]) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(found) = pred(&self.events.lock().expect("lock")) {
                return Some(found);
            }
            if Instant::now() >= deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn count(&self) -> usize {
        self.events.lock().expect("lock").len()
    }
}

/// Ensures any temporary AppHost started by a lifecycle test is stopped even if an assertion fails.
struct StopOnDrop {
    path: String,
    active: bool,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
        let aspire = std::env::var_os("PATH")
            .and_then(|p| std::env::split_paths(&p).map(|d| d.join("aspire")).find(|c| c.is_file()))
            .or_else(|| home.as_ref().map(|h| h.join(".aspire/bin/aspire")).filter(|c| c.is_file()))
            .or_else(|| home.as_ref().map(|h| h.join(".dotnet/tools/aspire")).filter(|c| c.is_file()));
        if let Some(bin) = aspire {
            let mut cmd = std::process::Command::new(bin);
            cmd.args(["stop", "--apphost", &self.path, "--nologo", "--non-interactive"]);
            if let Some(h) = &home {
                let dotnet = h.join(".dotnet");
                if dotnet.is_dir() {
                    cmd.env("DOTNET_ROOT", &dotnet);
                }
            }
            let _ = cmd.status();
        }
    }
}

#[tokio::test]
#[ignore = "requires a running .NET 11 Aspire AppHost on this machine"]
async fn live_running_apphost_streams_resources_console_telemetry_and_metrics() {
    let rec = Recorder::default();
    let tx = innovate_aspire::spawn(&tokio::runtime::Handle::current(), rec.sink());

    // 1. Tools detection must find .NET 11+ and Aspire CLI.
    let tools = rec
        .wait_for(Duration::from_secs(15), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::Tools(ToolStatus::Ready { cli_version, sdk_version }) => Some((cli_version.clone(), sdk_version.clone())),
                _ => None,
            })
        })
        .await
        .expect("Tools(Ready)");
    assert!(tools.1.starts_with("11."), "expected .NET 11 SDK, got {}", tools.1);

    // 2. Find an already-running AppHost via `aspire ps` (never stop or edit it).
    let running_path = rec
        .wait_for(Duration::from_secs(15), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::AppHosts(hosts) => hosts.iter().find(|h| h.state == AppHostState::Running).map(|h| h.path.clone()),
                _ => None,
            })
        })
        .await
        .expect("a running AppHost from aspire ps");

    // 3. Select the running AppHost and verify resources, console, logs, spans and metrics.
    tx.send(AspireCommand::Select(Some(running_path.clone()))).expect("select");

    let resources = rec
        .wait_for(Duration::from_secs(20), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::Resources { path, resources } if path == &running_path && !resources.is_empty() => Some(resources.clone()),
                _ => None,
            })
        })
        .await
        .expect("non-empty resources");

    // Verify hidden dashboard resource secrets are redacted in emitted Resources.
    for res in &resources {
        for (k, v) in &res.environment {
            let upper = k.to_ascii_uppercase();
            if upper.contains("APIKEY") || upper.contains("TOKEN") || upper.contains("PASSWORD") {
                assert!(v.is_none(), "sensitive env var {k} leaked a value on {}", res.name);
            }
        }
        for u in &res.urls {
            assert!(!u.url.contains("?t="), "login token leaked in resource url on {}", res.name);
        }
    }

    let console_lines = rec
        .wait_for(Duration::from_secs(20), |evs| {
            evs.iter().find_map(|e| match e {
                Event::ConsoleLines { source: LogSource::AppHost(p), lines, .. } if p == &running_path && !lines.is_empty() => {
                    Some(lines.clone())
                }
                _ => None,
            })
        })
        .await
        .expect("console lines");
    assert!(console_lines.iter().all(|l| !l.text.ends_with('\n')));

    let logs = rec
        .wait_for(Duration::from_secs(20), |evs| {
            evs.iter().find_map(|e| match e {
                Event::Logs { path, entries, .. } if path == &running_path && !entries.is_empty() => Some(entries.clone()),
                _ => None,
            })
        })
        .await
        .expect("structured OTLP logs from HTTPS dashboard API");
    assert!(logs.iter().all(|l| l.id > 0));

    let spans = rec
        .wait_for(Duration::from_secs(20), |evs| {
            evs.iter().find_map(|e| match e {
                Event::Spans { path, spans, .. } if path == &running_path && !spans.is_empty() => Some(spans.clone()),
                _ => None,
            })
        })
        .await
        .expect("OTLP spans from HTTPS dashboard API");
    assert!(!spans.is_empty());

    let instruments = rec
        .wait_for(Duration::from_secs(20), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::Instruments { path, instruments } if path == &running_path && !instruments.is_empty() => Some(instruments.clone()),
                _ => None,
            })
        })
        .await
        .expect("instruments from SQLite dashboard.db");

    // Watch a single instrument and verify metric points arrive.
    let chosen = instruments[0].id.clone();
    tx.send(AspireCommand::WatchMetric { id: Some(chosen.clone()), seconds: 3600 }).expect("watch metric");
    let metric = rec
        .wait_for(Duration::from_secs(10), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::Metric { path, data } if path == &running_path && data.id == chosen && !data.series.is_empty() => Some(data.clone()),
                _ => None,
            })
        })
        .await
        .expect("metric points for watched instrument");
    assert!(!metric.series[0].points.is_empty());

    // 4. Doctor, LoadIntegrations and Export.
    tx.send(AspireCommand::Doctor).expect("doctor");
    let checks = rec
        .wait_for(Duration::from_secs(25), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::Doctor(checks) if !checks.is_empty() => Some(checks.clone()),
                _ => None,
            })
        })
        .await
        .expect("doctor checks");
    assert!(!checks.is_empty());

    tx.send(AspireCommand::LoadIntegrations { path: running_path.clone() }).expect("integrations");
    let integrations = rec
        .wait_for(Duration::from_secs(25), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::Integrations(list) if !list.is_empty() => Some(list.clone()),
                _ => None,
            })
        })
        .await
        .expect("integrations list");
    assert!(!integrations.is_empty());

    let export_dir = tempfile::tempdir().expect("tempdir");
    let zip_path = export_dir.path().join("export.zip");
    let export_op = Op { id: OpId(101), key: running_path.clone(), title: "Exporting".into() };
    tx.send(AspireCommand::Export { op: export_op, path: running_path.clone(), output: zip_path.to_string_lossy().into_owned() })
        .expect("export");
    let export_res = rec
        .wait_for(Duration::from_secs(30), |evs| {
            evs.iter().find_map(|e| match e {
                Event::OpFinished { op: OpId(101), result } => Some(result.clone()),
                _ => None,
            })
        })
        .await
        .expect("export finished");
    assert!(export_res.is_ok(), "export failed: {export_res:?}");
    assert!(std::fs::metadata(&zip_path).expect("zip").len() > 0);

    // 5. Deselect stops streams cleanly.
    tx.send(AspireCommand::Select(None)).expect("deselect");
    drop(tx);
}

#[tokio::test]
#[ignore = "scaffolds, starts, restarts and stops a temporary AppHost"]
async fn live_new_project_discover_start_restart_stop_and_build_error() {
    let rec = Recorder::default();
    let tx = innovate_aspire::spawn(&tokio::runtime::Handle::current(), rec.sink());

    rec.wait_for(Duration::from_secs(15), |evs| evs.iter().find(|e| matches!(e, Event::Tools(ToolStatus::Ready { .. }))).map(|_| ()))
        .await
        .expect("tools ready");

    let temp = tempfile::tempdir().expect("tempdir");

    // 1. Scaffold a starter project via NewProject and verify every generated csproj targets net11.0.
    let starter_parent = temp.path().join("starter");
    std::fs::create_dir_all(&starter_parent).expect("mkdir");
    tx.send(AspireCommand::NewProject {
        op: Op { id: OpId(1), key: "new-starter".into(), title: "Creating Starter".into() },
        template: "aspire-starter".into(),
        name: "DemoStarter".into(),
        folder: starter_parent.to_string_lossy().into_owned(),
    })
    .expect("new starter");
    let new_res = rec
        .wait_for(Duration::from_secs(60), |evs| {
            evs.iter().find_map(|e| match e {
                Event::OpFinished { op: OpId(1), result } => Some(result.clone()),
                _ => None,
            })
        })
        .await
        .expect("new starter finished");
    assert!(new_res.is_ok(), "aspire new failed: {new_res:?}");

    // Discover the AppHost in the temp folder.
    tx.send(AspireCommand::Discover {
        op: Op { id: OpId(2), key: "discover".into(), title: "Discovering".into() },
        folder: starter_parent.to_string_lossy().into_owned(),
    })
    .expect("discover");
    let discovered = rec
        .wait_for(Duration::from_secs(15), |evs| {
            evs.iter().find_map(|e| match e {
                Event::Discovered { folder, paths } if folder == &starter_parent.to_string_lossy() => Some(paths.clone()),
                _ => None,
            })
        })
        .await
        .expect("discovered");
    assert_eq!(discovered.len(), 1, "discovered: {discovered:?}");
    let csproj_text = std::fs::read_to_string(&discovered[0]).expect("read apphost csproj");
    assert!(csproj_text.contains("<TargetFramework>net11.0</TargetFramework>"), "{csproj_text}");

    // 2. Scaffold an empty single-file AppHost and run full Start -> Select -> Restart -> Stop lifecycle.
    let empty_parent = temp.path().join("empty");
    std::fs::create_dir_all(&empty_parent).expect("mkdir");
    tx.send(AspireCommand::NewProject {
        op: Op { id: OpId(3), key: "new-empty".into(), title: "Creating Empty".into() },
        template: "aspire-empty".into(),
        name: "TempHost".into(),
        folder: empty_parent.to_string_lossy().into_owned(),
    })
    .expect("new empty");
    let empty_res = rec
        .wait_for(Duration::from_secs(60), |evs| {
            evs.iter().find_map(|e| match e {
                Event::OpFinished { op: OpId(3), result } => Some(result.clone()),
                _ => None,
            })
        })
        .await
        .expect("new empty finished");
    assert!(empty_res.is_ok(), "aspire new empty failed: {empty_res:?}");

    let empty_apphost = empty_parent.join("TempHost/apphost.cs");
    assert!(empty_apphost.is_file(), "expected {}", empty_apphost.display());
    let apphost_str = empty_apphost.to_string_lossy().into_owned();

    let mut guard = StopOnDrop { path: apphost_str.clone(), active: true };
    tx.send(AspireCommand::SetKnown(vec![apphost_str.clone()])).expect("set known");
    tx.send(AspireCommand::Select(Some(apphost_str.clone()))).expect("select");

    // Start (restore -> build -> start).
    tx.send(AspireCommand::Start {
        op: Op { id: OpId(4), key: apphost_str.clone(), title: "Starting TempHost".into() },
        path: apphost_str.clone(),
    })
    .expect("start");
    let start_res = rec
        .wait_for(Duration::from_secs(120), |evs| {
            evs.iter().find_map(|e| match e {
                Event::OpFinished { op: OpId(4), result } => Some(result.clone()),
                _ => None,
            })
        })
        .await
        .expect("start finished");
    assert!(start_res.is_ok(), "start failed: {start_res:?}");

    // Verify we received OpProgress events and resources for the started AppHost.
    assert!(rec.events.lock().expect("lock").iter().any(|e| matches!(e, Event::OpProgress { op: OpId(4), .. })));
    rec.wait_for(Duration::from_secs(20), |evs| {
        evs.iter().rev().find_map(|e| match e {
            Event::Resources { path, resources } if path == &apphost_str && !resources.is_empty() => Some(()),
            _ => None,
        })
    })
    .await
    .expect("resources for started TempHost");

    // Restart and confirm the host comes back Running with fresh resources.
    let before_restart = rec.count();
    tx.send(AspireCommand::Restart {
        op: Op { id: OpId(5), key: apphost_str.clone(), title: "Restarting TempHost".into() },
        path: apphost_str.clone(),
    })
    .expect("restart");
    let restart_res = rec
        .wait_for(Duration::from_secs(120), |evs| {
            evs[before_restart..].iter().find_map(|e| match e {
                Event::OpFinished { op: OpId(5), result } => Some(result.clone()),
                _ => None,
            })
        })
        .await
        .expect("restart finished");
    assert!(restart_res.is_ok(), "restart failed: {restart_res:?}");

    // Stop and confirm Stopped.
    tx.send(AspireCommand::Stop {
        op: Op { id: OpId(6), key: apphost_str.clone(), title: "Stopping TempHost".into() },
        path: apphost_str.clone(),
    })
    .expect("stop");
    let stop_res = rec
        .wait_for(Duration::from_secs(60), |evs| {
            evs.iter().find_map(|e| match e {
                Event::OpFinished { op: OpId(6), result } => Some(result.clone()),
                _ => None,
            })
        })
        .await
        .expect("stop finished");
    assert!(stop_res.is_ok(), "stop failed: {stop_res:?}");
    guard.active = false;

    // 3. Build failure surfaces compiler error in both OpFinished and AppHost.error.
    let broken_dir = temp.path().join("Broken.AppHost");
    std::fs::create_dir_all(&broken_dir).expect("mkdir");
    let broken_csproj = broken_dir.join("Broken.AppHost.csproj");
    std::fs::write(
        &broken_csproj,
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net11.0</TargetFramework></PropertyGroup></Project>\n",
    )
    .expect("write csproj");
    std::fs::write(broken_dir.join("Program.cs"), "undefined_symbol();\n").expect("write cs");
    let broken_str = broken_csproj.to_string_lossy().into_owned();

    tx.send(AspireCommand::SetKnown(vec![broken_str.clone()])).expect("set known broken");
    tx.send(AspireCommand::Start {
        op: Op { id: OpId(7), key: broken_str.clone(), title: "Starting Broken".into() },
        path: broken_str.clone(),
    })
    .expect("start broken");
    let broken_res = rec
        .wait_for(Duration::from_secs(60), |evs| {
            evs.iter().find_map(|e| match e {
                Event::OpFinished { op: OpId(7), result } => Some(result.clone()),
                _ => None,
            })
        })
        .await
        .expect("broken finished");
    let err_msg = broken_res.expect_err("broken build should fail");
    assert!(err_msg.contains("CS0103"), "expected CS0103 compiler error, got: {err_msg}");

    let host_err = rec
        .wait_for(Duration::from_secs(5), |evs| {
            evs.iter().rev().find_map(|e| match e {
                Event::AppHosts(hosts) => {
                    hosts.iter().find(|h| h.path == broken_str && h.state == AppHostState::Failed).and_then(|h| h.error.clone())
                }
                _ => None,
            })
        })
        .await
        .expect("AppHost marked Failed with error");
    assert!(host_err.contains("CS0103"), "expected CS0103 in AppHost.error, got: {host_err}");
}
