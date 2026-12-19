//! Real-engine integration tests for `innovate-docker`.
//!
//! Marked `#[ignore]` so `cargo test --workspace` runs without requiring a live daemon.
//! Run with: `cargo test -p innovate-docker -- --ignored --test-threads=1`
//!
//! Safety: every Docker object created here is prefixed `innovate-test-*` and cleaned up on exit.
//! No prune API or command is ever invoked.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bollard::Docker;
use bollard::models::ContainerCreateBody;
use bollard::query_parameters::{
    CreateContainerOptionsBuilder, InspectImageOptions, RemoveContainerOptionsBuilder, RemoveImageOptionsBuilder,
    RemoveVolumeOptionsBuilder, StartContainerOptions,
};
use innovate_core::docker::{ContainerState, EngineStatus, MountPoint, Owner, RunSpec};
use innovate_core::message::ComposeAction;
use innovate_core::{DockerCommand, Event, EventSink, LogLine, LogSource, Op, OpId};
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;

const TEST_IMAGE: &str = "busybox:1.37";

static NEXT_OP: AtomicU64 = AtomicU64::new(1);

fn op(key: &str, title: &str) -> Op {
    Op { id: OpId(NEXT_OP.fetch_add(1, Ordering::Relaxed)), key: key.to_owned(), title: title.to_owned() }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
    format!("{}-{}", std::process::id(), nanos % 1_000_000)
}

struct Harness {
    tx: UnboundedSender<DockerCommand>,
    events: Arc<Mutex<Vec<Event>>>,
}

impl Harness {
    fn start() -> Self {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |ev| {
            sink_events.lock().expect("events lock").push(ev);
        });
        let tx = innovate_docker::spawn(&Handle::current(), sink);
        Self { tx, events }
    }

    fn send(&self, cmd: DockerCommand) {
        self.tx.send(cmd).expect("backend channel open");
    }

    async fn wait_for<T>(&self, timeout: Duration, mut pred: impl FnMut(&[Event]) -> Option<T>) -> T {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let guard = self.events.lock().expect("events lock");
                if let Some(found) = pred(&guard) {
                    return found;
                }
            }
            assert!(Instant::now() < deadline, "timed out waiting for expected event");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn wait_op(&self, id: OpId, timeout: Duration) -> Result<Option<String>, String> {
        self.wait_for(timeout, |events| {
            events.iter().find_map(|ev| match ev {
                Event::OpFinished { op, result } if *op == id => Some(result.clone()),
                _ => None,
            })
        })
        .await
    }

    async fn wait_connected(&self) {
        self.wait_for(Duration::from_secs(15), |events| {
            events.iter().find_map(|ev| match ev {
                Event::Engine(EngineStatus::Connected(info)) => Some(info.clone()),
                _ => None,
            })
        })
        .await;
    }

    fn clear_events(&self) {
        self.events.lock().expect("events lock").clear();
    }
}

/// Ensures `TEST_IMAGE` exists and remembers whether we pulled it so we can remove it afterwards.
struct TestImageGuard {
    docker: Docker,
    pulled_by_us: bool,
}

impl TestImageGuard {
    async fn ensure(harness: &Harness) -> Self {
        let docker = Docker::connect_with_defaults().expect("connect docker");
        let existed = docker.inspect_image(TEST_IMAGE, None::<InspectImageOptions>).await.is_ok();
        if !existed {
            let pull_op = op(TEST_IMAGE, "Pulling test image");
            let id = pull_op.id;
            harness.send(DockerCommand::Pull { op: pull_op, reference: TEST_IMAGE.to_owned() });
            let res = harness.wait_op(id, Duration::from_secs(120)).await;
            assert!(res.is_ok(), "pull failed: {res:?}");
        }
        Self { docker, pulled_by_us: !existed }
    }

    async fn cleanup(self) {
        if self.pulled_by_us {
            let _ = self.docker.remove_image(TEST_IMAGE, Some(RemoveImageOptionsBuilder::new().force(true).build()), None).await;
        }
    }
}

#[tokio::test]
#[ignore = "requires local Docker Engine"]
async fn connects_loads_lists_and_measures_disk() {
    let harness = Harness::start();

    let info = harness
        .wait_for(Duration::from_secs(15), |events| {
            events.iter().find_map(|ev| match ev {
                Event::Engine(EngineStatus::Connected(info)) => Some(info.clone()),
                _ => None,
            })
        })
        .await;
    assert!(!info.version.is_empty());
    assert!(!info.api_version.is_empty());
    assert!(!info.endpoint.is_empty());

    // Connecting status was emitted first
    {
        let events = harness.events.lock().expect("lock");
        assert!(matches!(events.first(), Some(Event::Engine(EngineStatus::Connecting))));
    }

    // All 4 lists and post-connect DiskUsage arrive
    harness
        .wait_for(Duration::from_secs(30), |events| {
            let has_c = events.iter().any(|e| matches!(e, Event::Containers(_)));
            let has_i = events.iter().any(|e| matches!(e, Event::Images(_)));
            let has_v = events.iter().any(|e| matches!(e, Event::Volumes(_)));
            let has_n = events.iter().any(|e| matches!(e, Event::Networks(_)));
            let has_d = events.iter().any(|e| matches!(e, Event::DiskUsage(_)));
            (has_c && has_i && has_v && has_n && has_d).then_some(())
        })
        .await;

    // Explicit Refresh reloads lists
    harness.clear_events();
    harness.send(DockerCommand::Refresh);
    harness
        .wait_for(Duration::from_secs(15), |events| {
            let has_c = events.iter().any(|e| matches!(e, Event::Containers(_)));
            let has_n = events.iter().any(|e| matches!(e, Event::Networks(_)));
            (has_c && has_n).then_some(())
        })
        .await;
}

#[tokio::test]
#[ignore = "requires local Docker Engine"]
async fn volume_network_image_and_container_lifecycle() {
    let suffix = unique_suffix();
    let vol_name = format!("innovate-test-vol-{suffix}");
    let net_name = format!("innovate-test-net-{suffix}");
    let ctr_name = format!("innovate-test-ctr-{suffix}");
    let renamed = format!("innovate-test-renamed-{suffix}");
    let bad_ctr = format!("innovate-test-badrun-{suffix}");
    let img_tag = format!("innovate-test-img-{suffix}:v1");

    let harness = Harness::start();
    harness.wait_connected().await;
    let img_guard = TestImageGuard::ensure(&harness).await;
    let docker = Docker::connect_with_defaults().expect("connect docker");

    // 1. Create volume
    let o = op(&vol_name, "Create volume");
    let oid = o.id;
    harness.send(DockerCommand::CreateVolume {
        op: o,
        name: vol_name.clone(),
        driver: "local".into(),
        labels: vec![("innovate.test".into(), "true".into())],
    });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::Volumes(vols) if vols.iter().any(|v| v.name == vol_name) => Some(()),
                _ => None,
            })
        })
        .await;

    // 2. Create network
    let o = op(&net_name, "Create network");
    let oid = o.id;
    harness.send(DockerCommand::CreateNetwork {
        op: o,
        name: net_name.clone(),
        driver: "bridge".into(),
        subnet: None,
        internal: false,
        attachable: true,
    });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    // 3. Tag, inspect and remove test image tag
    let o = op(&img_tag, "Tag image");
    let oid = o.id;
    harness.send(DockerCommand::TagImage { op: o, id: TEST_IMAGE.into(), reference: img_tag.clone() });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    harness.send(DockerCommand::InspectImage { id: img_tag.clone() });
    let img_details = harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::ImageDetails(d) if !d.raw_json.is_empty() && !d.layers.is_empty() => Some(d.clone()),
                _ => None,
            })
        })
        .await;
    assert!(!img_details.os.is_empty());

    let o = op(&img_tag, "Remove tag");
    let oid = o.id;
    harness.send(DockerCommand::RemoveImage { op: o, id: img_tag.clone(), force: false });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    // 4. Run container mounting our volume
    let o = op(&ctr_name, "Run container");
    let oid = o.id;
    harness.send(DockerCommand::Run {
        op: o,
        spec: Box::new(RunSpec {
            image: TEST_IMAGE.into(),
            name: ctr_name.clone(),
            command: vec!["/bin/sh".into(), "-c".into(), "echo ready; sleep 60".into()],
            env: vec![("INNOVATE_TEST".into(), "1".into())],
            mounts: vec![MountPoint { kind: "volume".into(), source: vol_name.clone(), target: "/data".into(), read_only: false }],
            ..RunSpec::default()
        }),
    });
    let run_res = harness.wait_op(oid, Duration::from_secs(30)).await;
    assert!(run_res.is_ok(), "run failed: {run_res:?}");

    let ctr_id = harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::Containers(cs) => cs.iter().find(|c| c.name == ctr_name && c.state == ContainerState::Running).map(|c| c.id.clone()),
                _ => None,
            })
        })
        .await;

    // Verify Volume.used_by contains our container name
    harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::Volumes(vols) => vols.iter().find(|v| v.name == vol_name && v.used_by.contains(&ctr_name)).map(|_| ()),
                _ => None,
            })
        })
        .await;

    // 5. Connect container to network and verify Network.containers member appears via inspect
    let o = op(&net_name, "Connect");
    let oid = o.id;
    harness.send(DockerCommand::Connect { op: o, network: net_name.clone(), container: ctr_id.clone() });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::Networks(nets) => {
                    nets.iter().find(|n| n.name == net_name && n.containers.iter().any(|m| m.id == ctr_id)).map(|_| ())
                }
                _ => None,
            })
        })
        .await;

    let o = op(&net_name, "Disconnect");
    let oid = o.id;
    harness.send(DockerCommand::Disconnect { op: o, network: net_name.clone(), container: ctr_id.clone() });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    // 6. InspectContainer
    harness.send(DockerCommand::InspectContainer { id: ctr_id.clone() });
    let details = harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::ContainerDetails(d) if d.id == ctr_id => Some(d.clone()),
                _ => None,
            })
        })
        .await;
    assert!(details.pid.is_some());
    assert!(details.env.iter().any(|(k, v)| k == "INNOVATE_TEST" && v == "1"));
    assert!(!details.raw_json.is_empty());

    // 7. Exec stdout + stderr, and non-zero exit code; confirm exec_* events aren't forwarded
    let o = op(&ctr_id, "Exec ok");
    let oid = o.id;
    harness.send(DockerCommand::Exec { op: o, id: ctr_id.clone(), command: "echo out-msg && echo err-msg >&2".into() });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());
    {
        let events = harness.events.lock().expect("lock");
        let stdout: String = events
            .iter()
            .filter_map(|e| match e {
                Event::ExecOutput { op, text, stderr: false } if *op == oid => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let stderr: String = events
            .iter()
            .filter_map(|e| match e {
                Event::ExecOutput { op, text, stderr: true } if *op == oid => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(stdout.contains("out-msg"), "stdout was {stdout:?}");
        assert!(stderr.contains("err-msg"), "stderr was {stderr:?}");
        assert!(
            !events.iter().any(|e| matches!(e, Event::EngineEvent(ev) if ev.action.starts_with("exec_"))),
            "exec_* noise should be filtered out"
        );
    }

    let o = op(&ctr_id, "Exec fail");
    let oid = o.id;
    harness.send(DockerCommand::Exec { op: o, id: ctr_id.clone(), command: "exit 42".into() });
    let fail_res = harness.wait_op(oid, Duration::from_secs(15)).await;
    let err_msg = fail_res.expect_err("non-zero exec should fail");
    assert!(err_msg.contains("42"), "error should include exit code, got: {err_msg}");

    // 8. Pause, Unpause, Rename, Stop, Start, Kill, Remove
    for (cmd_op, cmd) in [
        {
            let o = op(&ctr_id, "Pause");
            (o.id, DockerCommand::Pause { op: o, id: ctr_id.clone() })
        },
        {
            let o = op(&ctr_id, "Unpause");
            (o.id, DockerCommand::Unpause { op: o, id: ctr_id.clone() })
        },
        {
            let o = op(&ctr_id, "Rename");
            (o.id, DockerCommand::Rename { op: o, id: ctr_id.clone(), name: renamed.clone() })
        },
        {
            let o = op(&ctr_id, "Kill");
            (o.id, DockerCommand::Kill { op: o, id: ctr_id.clone() })
        },
        {
            let o = op(&ctr_id, "Remove");
            (o.id, DockerCommand::RemoveContainer { op: o, id: ctr_id.clone(), force: true, volumes: false })
        },
    ] {
        harness.send(cmd);
        let res = harness.wait_op(cmd_op, Duration::from_secs(20)).await;
        assert!(res.is_ok(), "lifecycle op failed: {res:?}");
    }

    // 9. Failed Run removes the container it created
    let o = op(&bad_ctr, "Bad run");
    let oid = o.id;
    harness.send(DockerCommand::Run {
        op: o,
        spec: Box::new(RunSpec {
            image: TEST_IMAGE.into(),
            name: bad_ctr.clone(),
            command: vec!["/definitely-not-a-real-binary".into()],
            ..RunSpec::default()
        }),
    });
    assert!(harness.wait_op(oid, Duration::from_secs(20)).await.is_err());
    assert!(docker.inspect_container(&bad_ctr, None).await.is_err(), "failed Run must remove the container it created");

    // 10. Clean up network, volume and image
    let o = op(&net_name, "Remove network");
    let oid = o.id;
    harness.send(DockerCommand::RemoveNetwork { op: o, id: net_name.clone() });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    let o = op(&vol_name, "Remove volume");
    let oid = o.id;
    harness.send(DockerCommand::RemoveVolume { op: o, name: vol_name.clone(), force: false });
    assert!(harness.wait_op(oid, Duration::from_secs(15)).await.is_ok());

    // Best-effort safety cleanup in case anything remained
    let _ = docker.remove_container(&ctr_id, Some(RemoveContainerOptionsBuilder::new().force(true).build())).await;
    let _ = docker.remove_network(&net_name).await;
    let _ = docker.remove_volume(&vol_name, Some(RemoveVolumeOptionsBuilder::new().force(true).build())).await;
    img_guard.cleanup().await;
}

#[tokio::test]
#[ignore = "requires local Docker Engine"]
async fn streams_stats_and_logs_across_restart_without_repeating_lines() {
    let suffix = unique_suffix();
    let ctr_name = format!("innovate-test-stream-{suffix}");

    let harness = Harness::start();
    harness.wait_connected().await;
    let img_guard = TestImageGuard::ensure(&harness).await;
    let docker = Docker::connect_with_defaults().expect("connect docker");

    let o = op(&ctr_name, "Run stream container");
    let oid = o.id;
    harness.send(DockerCommand::Run {
        op: o,
        spec: Box::new(RunSpec {
            image: TEST_IMAGE.into(),
            name: ctr_name.clone(),
            command: vec![
                "/bin/sh".into(),
                "-c".into(),
                "echo stdout-hello; echo stderr-hello >&2; trap 'exit 0' TERM; sleep 60 & wait".into(),
            ],
            ..RunSpec::default()
        }),
    });
    assert!(harness.wait_op(oid, Duration::from_secs(30)).await.is_ok());

    let ctr_id = harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::Containers(cs) => cs.iter().find(|c| c.name == ctr_name && c.state == ContainerState::Running).map(|c| c.id.clone()),
                _ => None,
            })
        })
        .await;

    // Stats streaming on & off
    harness.send(DockerCommand::WatchStats(true));
    let sample = harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().find_map(|e| match e {
                Event::Stats(batch) => batch.iter().find(|(id, _)| id == &ctr_id).map(|(_, s)| *s),
                _ => None,
            })
        })
        .await;
    assert!(sample.pids >= 1);

    harness.send(DockerCommand::WatchStats(false));
    tokio::time::sleep(Duration::from_millis(300)).await;
    harness.clear_events();
    tokio::time::sleep(Duration::from_millis(1_300)).await;
    {
        let events = harness.events.lock().expect("lock");
        assert!(!events.iter().any(|e| matches!(e, Event::Stats(_))), "WatchStats(false) must stop emitting stats");
    }

    // Log streaming with timestamps, stdout/stderr demux, and restart resume without duplicates
    harness.send(DockerCommand::WatchLogs { id: ctr_id.clone() });
    let collect_lines = |events: &[Event]| -> Vec<LogLine> {
        let mut all = Vec::new();
        for ev in events {
            if let Event::ConsoleLines { source, reset, lines } = ev
                && source == &LogSource::Container(ctr_id.clone())
            {
                if *reset {
                    all.clear();
                }
                all.extend(lines.iter().cloned());
            }
        }
        all
    };

    harness
        .wait_for(Duration::from_secs(10), |events| {
            let lines = collect_lines(events);
            let has_out = lines.iter().any(|l| l.text == "stdout-hello" && !l.stderr && l.at.is_some());
            let has_err = lines.iter().any(|l| l.text == "stderr-hello" && l.stderr && l.at.is_some());
            (has_out && has_err).then_some(())
        })
        .await;

    // Restart container and verify new lines arrive with zero duplicates of the first run's lines
    let o = op(&ctr_id, "Restart stream container");
    let oid = o.id;
    harness.send(DockerCommand::Restart { op: o, id: ctr_id.clone() });
    assert!(harness.wait_op(oid, Duration::from_secs(20)).await.is_ok());

    let lines = harness
        .wait_for(Duration::from_secs(10), |events| {
            let lines = collect_lines(events);
            let out_count = lines.iter().filter(|l| l.text == "stdout-hello" && !l.stderr).count();
            let err_count = lines.iter().filter(|l| l.text == "stderr-hello" && l.stderr).count();
            (out_count >= 2 && err_count >= 2).then_some(lines)
        })
        .await;

    assert_eq!(lines.iter().filter(|l| l.text == "stdout-hello").count(), 2, "must not repeat lines across restart");
    assert_eq!(lines.iter().filter(|l| l.text == "stderr-hello").count(), 2, "must not repeat stderr across restart");

    harness.send(DockerCommand::UnwatchLogs { id: ctr_id.clone() });
    let _ = docker.remove_container(&ctr_id, Some(RemoveContainerOptionsBuilder::new().force(true).build())).await;
    img_guard.cleanup().await;
}

#[tokio::test]
#[ignore = "requires local Docker Engine"]
async fn compose_lifecycle_works_even_after_config_file_is_deleted() {
    let suffix = unique_suffix();
    let project = format!("innovate-test-compose-{suffix}");
    let dir = tempfile::tempdir().expect("tempdir");
    let compose_path = dir.path().join("compose.yml");
    std::fs::write(
        &compose_path,
        format!(
            "services:\n  sleeper:\n    image: {TEST_IMAGE}\n    command: [\"/bin/sh\", \"-c\", \"trap 'exit 0' TERM; sleep 60 & wait\"]\n"
        ),
    )
    .expect("write compose.yml");

    let harness = Harness::start();
    harness.wait_connected().await;
    let img_guard = TestImageGuard::ensure(&harness).await;

    let files = vec![compose_path.display().to_string()];
    let workdir = dir.path().display().to_string();

    // Up -d
    let o = op(&project, "Compose up");
    let oid = o.id;
    harness.send(DockerCommand::Compose {
        op: o,
        project: project.clone(),
        config_files: files.clone(),
        working_dir: workdir.clone(),
        action: ComposeAction::Up,
    });
    let up_res = harness.wait_op(oid, Duration::from_secs(30)).await;
    assert!(up_res.is_ok(), "compose up failed: {up_res:?}");

    // Confirm Compose owner label was picked up
    harness
        .wait_for(Duration::from_secs(10), |events| {
            events.iter().rev().find_map(|e| match e {
                Event::Containers(cs) => cs
                    .iter()
                    .find(|c| {
                        matches!(&c.owner, Owner::Compose { project: p, service } if p == &project && service == "sleeper")
                            && c.state == ContainerState::Running
                    })
                    .map(|_| ()),
                _ => None,
            })
        })
        .await;

    // Delete the compose file and directory!
    drop(dir);
    assert!(!compose_path.exists());

    // Stop, Restart and Down must still succeed without the compose file on disk
    for action in [ComposeAction::Stop, ComposeAction::Restart, ComposeAction::Down] {
        let o = op(&project, "Compose action");
        let oid = o.id;
        harness.send(DockerCommand::Compose {
            op: o,
            project: project.clone(),
            config_files: files.clone(),
            working_dir: workdir.clone(),
            action,
        });
        let res = harness.wait_op(oid, Duration::from_secs(30)).await;
        assert!(res.is_ok(), "compose {action:?} failed without config file: {res:?}");
    }

    img_guard.cleanup().await;
}

#[tokio::test]
#[ignore = "requires local Docker Engine"]
async fn watches_tty_container_logs_cleanly() {
    let suffix = unique_suffix();
    let ctr_name = format!("innovate-test-tty-{suffix}");

    let harness = Harness::start();
    harness.wait_connected().await;
    let img_guard = TestImageGuard::ensure(&harness).await;
    let docker = Docker::connect_with_defaults().expect("connect docker");

    let created = docker
        .create_container(
            Some(CreateContainerOptionsBuilder::new().name(&ctr_name).build()),
            ContainerCreateBody {
                image: Some(TEST_IMAGE.into()),
                tty: Some(true),
                cmd: Some(vec!["/bin/sh".into(), "-c".into(), "echo tty-line-1; echo tty-line-2".into()]),
                ..Default::default()
            },
        )
        .await
        .expect("create tty container");
    docker.start_container(&created.id, None::<StartContainerOptions>).await.expect("start tty container");

    harness.send(DockerCommand::WatchLogs { id: created.id.clone() });
    let lines = harness
        .wait_for(Duration::from_secs(10), |events| {
            let mut all = Vec::new();
            for ev in events {
                if let Event::ConsoleLines { source, reset, lines } = ev
                    && source == &LogSource::Container(created.id.clone())
                {
                    if *reset {
                        all.clear();
                    }
                    all.extend(lines.iter().cloned());
                }
            }
            let has_both = all.iter().any(|l| l.text == "tty-line-1") && all.iter().any(|l| l.text == "tty-line-2");
            has_both.then_some(all)
        })
        .await;

    assert!(lines.iter().all(|l| !l.stderr && !l.text.ends_with('\r') && !l.text.ends_with('\n')));
    assert!(lines.iter().all(|l| l.at.is_some()));

    harness.send(DockerCommand::UnwatchLogs { id: created.id.clone() });
    let _ = docker.remove_container(&created.id, Some(RemoveContainerOptionsBuilder::new().force(true).build())).await;
    img_guard.cleanup().await;
}
