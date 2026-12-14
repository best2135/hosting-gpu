use protocol::{
    BlobHash, CreateJob, CyclesDevice, EngineInstall, GpuSpec, GpuVendor, InputFile, JobSpec,
    TaskPayload,
};
use tokio::sync::mpsc::{Receiver, channel};

use super::{
    tests::{alice, host_id, spec},
    *,
};

const NOW: Now = Now {
    wall: 1000,
    mono: 1000,
};

fn render_job(registry: &mut Registry, frames: &str, targets: Vec<HostId>, now: UnixMs) -> Job {
    let entry = entry(frames, targets, now);
    let job = entry.job.clone();
    registry.insert_job(entry);
    job
}

pub(crate) fn entry(frames: &str, target_hosts: Vec<HostId>, now: UnixMs) -> RenderJob {
    RenderJob::new(
        CreateJob {
            tasks_per_gpu: 1,
            name: "Render test".into(),
            spec: JobSpec::Blender {
                blend_file: "scene.blend".into(),
                scene: None,
                frames: frames.into(),
                chunk_size: 1,
                format: "PNG".into(),
                device: CyclesDevice::Cpu,
                render_engine: None,
                samples: None,
                resolution: None,
                python_script: None,
                encode_video: false,
                video_fps: None,
                video_crf: None,
            },
            inputs: vec![InputFile {
                rel_path: "scene.blend".into(),
                hash: BlobHash("0".repeat(64)),
                size_bytes: 0,
            }],
            target_hosts,
        },
        alice(),
        now,
    )
    .unwrap()
}

#[track_caller]
fn connect(
    registry: &mut Registry,
    conn: ConnId,
    host: HostId,
    indices: &[u32],
    blender: bool,
    paused: bool,
) -> Receiver<CoordinatorMessage> {
    let mut spec = spec("render host");
    if blender {
        spec.engines.push(EngineInstall {
            engine: Engine::Blender,
            version: "5.3".into(),
            path: "blender".into(),
            source: Default::default(),
        });
    }
    spec.gpus = indices
        .iter()
        .map(|index| GpuSpec {
            index: *index,
            uuid: format!("gpu-{index}"),
            name: "GPU".into(),
            vendor: GpuVendor::Nvidia,
            vram_bytes: 16,
            driver_version: "1".into(),
            cuda_version: None,
            power_limit_w: None,
        })
        .collect();
    connect_spec(registry, conn, host, spec, paused)
}

#[track_caller]
fn connect_spec(
    registry: &mut Registry,
    conn: ConnId,
    host: HostId,
    spec: HostSpec,
    paused: bool,
) -> Receiver<CoordinatorMessage> {
    let (admission, _) = registry
        .admit(
            Hello {
                owner: alice(),
                host_id: host,
                spec,
                paused,
                peer_ip: std::net::Ipv4Addr::UNSPECIFIED.into(),
            },
            NOW,
        )
        .unwrap();
    let (sender, mut receiver) = channel(AGENT_QUEUE);
    registry.join(admission, conn, sender);
    assert!(matches!(
        receiver.try_recv(),
        Ok(CoordinatorMessage::Welcome { .. })
    ));
    receiver
}

fn schedule(registry: &mut Registry) -> Effects {
    let (effects, dispatches) = registry.schedule(NOW.wall);
    for dispatch in dispatches {
        dispatch.permit.send(CoordinatorMessage::AssignTask {
            assignment: dispatch.assignment,
        });
    }
    effects
}

#[track_caller]
fn assignment(receiver: &mut Receiver<CoordinatorMessage>) -> TaskAssignment {
    match receiver.try_recv() {
        Ok(CoordinatorMessage::AssignTask { assignment }) => assignment,
        message => panic!("wanted AssignTask, received {message:?}"),
    }
}

fn status(registry: &Registry, host: HostId) -> HostStatus {
    registry
        .hosts()
        .into_iter()
        .find(|item| item.host.id == host)
        .unwrap()
        .host
        .status
}

#[test]
fn schedules_oldest_job_first_and_one_task_per_eligible_gpu() {
    let mut registry = Registry::default();
    let mut chosen = connect(
        &mut registry,
        ConnId(1),
        host_id(1),
        &[0, 0, 2],
        true,
        false,
    );
    let mut no_engine = connect(&mut registry, ConnId(2), host_id(2), &[0], false, false);
    let mut paused = connect(&mut registry, ConnId(3), host_id(3), &[0], true, true);
    let mut untargeted = connect(&mut registry, ConnId(4), host_id(4), &[0], true, false);
    let targets = vec![host_id(1), host_id(2), host_id(3)];
    let newer = render_job(&mut registry, "9", targets.clone(), NOW.wall);
    let older = render_job(&mut registry, "3,1,5", targets, NOW.wall - 1);

    schedule(&mut registry);
    let first = assignment(&mut chosen);
    let second = assignment(&mut chosen);
    assert_eq!((first.job_id, second.job_id), (older.id, older.id));
    let TaskPayload::Blender {
        frames: first_frames,
        ..
    } = &first.payload
    else {
        panic!("expected Blender payload");
    };
    let TaskPayload::Blender {
        frames: second_frames,
        ..
    } = &second.payload
    else {
        panic!("expected Blender payload");
    };
    assert_eq!(
        (first_frames.as_slice(), second_frames.as_slice()),
        (&[1][..], &[3][..])
    );
    assert_ne!(first.gpu_index, second.gpu_index);
    assert_eq!([first.gpu_index, second.gpu_index], [0, 2]);
    assert_eq!(status(&registry, host_id(1)), HostStatus::Busy);
    for agent in [&mut chosen, &mut no_engine, &mut paused, &mut untargeted] {
        assert!(agent.try_recv().is_err());
    }

    let success = TaskOutcome::Succeeded { outputs: vec![] };
    registry.report(
        ConnId(1),
        first.task_id,
        first.attempt,
        TaskUpdate::Finished(success.clone()),
        NOW,
    );
    schedule(&mut registry);
    let third = assignment(&mut chosen);
    assert_eq!((third.job_id, third.gpu_index), (older.id, first.gpu_index));
    registry.report(
        ConnId(1),
        second.task_id,
        second.attempt,
        TaskUpdate::Finished(success),
        NOW,
    );
    schedule(&mut registry);
    assert_eq!(assignment(&mut chosen).job_id, newer.id);
}

#[test]
fn three_engine_failures_skip_failed_hosts_and_end_the_job() {
    let mut registry = Registry::default();
    let mut first_host = connect(&mut registry, ConnId(1), host_id(1), &[0], true, false);
    let job = render_job(&mut registry, "1", vec![], NOW.wall);
    schedule(&mut registry);
    let first = assignment(&mut first_host);
    let failure = |error: &str| {
        TaskUpdate::Finished(TaskOutcome::Failed {
            error: error.into(),
        })
    };

    let effects = registry.report(
        ConnId(1),
        first.task_id,
        first.attempt,
        failure("first"),
        NOW,
    );
    let change = &effects.jobs[&job.id];
    assert_eq!(change.tasks[&0].status, TaskStatus::Queued);
    assert_eq!(change.tasks[&0].failed_on, vec![host_id(1)]);
    schedule(&mut registry);
    assert!(first_host.try_recv().is_err());

    let mut second_host = connect(&mut registry, ConnId(2), host_id(2), &[0], true, false);
    schedule(&mut registry);
    let second = assignment(&mut second_host);
    assert_eq!(second.task_id, first.task_id);
    assert_eq!(second.attempt, first.attempt + 1);
    assert_eq!(
        registry.report(
            ConnId(2),
            first.task_id,
            first.attempt,
            failure("stale"),
            NOW
        ),
        Effects::default(),
    );
    assert_eq!(
        registry.report(
            ConnId(1),
            second.task_id,
            second.attempt,
            TaskUpdate::Started,
            NOW
        ),
        Effects::default(),
    );
    registry.report(
        ConnId(2),
        second.task_id,
        second.attempt,
        failure("second"),
        NOW,
    );

    let mut third_host = connect(&mut registry, ConnId(3), host_id(3), &[0], true, false);
    schedule(&mut registry);
    let third = assignment(&mut third_host);
    let effects = registry.report(
        ConnId(3),
        third.task_id,
        third.attempt,
        failure("third"),
        NOW,
    );
    let change = &effects.jobs[&job.id];
    assert_eq!(change.job.status, JobStatus::Failed);
    assert_eq!(change.job.error.as_deref(), Some("third"));
    assert_eq!(change.tasks[&0].status, TaskStatus::Failed);
    assert_eq!(
        change.tasks[&0].failed_on,
        [host_id(1), host_id(2), host_id(3)]
    );
    assert_eq!(status(&registry, host_id(3)), HostStatus::Idle);
    schedule(&mut registry);
    assert!(third_host.try_recv().is_err());
}

#[test]
fn pause_and_disconnect_requeue_without_charging_a_retry() {
    let mut registry = Registry::default();
    let conn = ConnId(1);
    let host = host_id(1);
    let mut agent = connect(&mut registry, conn, host, &[0], true, false);
    let job = render_job(&mut registry, "1", vec![], NOW.wall);
    schedule(&mut registry);
    let first = assignment(&mut agent);
    let task_id = first.task_id;
    assert_eq!(first.attempt, 1);
    registry.report(conn, task_id, first.attempt, TaskUpdate::Started, NOW);
    let progress = registry.report(
        conn,
        task_id,
        first.attempt,
        TaskUpdate::Progress {
            frames_done: 1,
            frame_progress: None,
        },
        NOW,
    );
    assert_eq!(progress.jobs[&job.id].job.frames_done, 1);
    let old_log = registry.report(
        conn,
        task_id,
        first.attempt,
        TaskUpdate::Log(vec!["old".into()]),
        NOW,
    );
    assert_eq!(
        old_log.logs,
        [LogWrite::Append(task_id, vec!["old".into()])]
    );

    let effects = registry.paused_changed(conn, true);
    let change = &effects.jobs[&job.id];
    assert_eq!(change.job.frames_done, 0);
    assert_eq!(change.tasks[&0].status, TaskStatus::Queued);
    assert_eq!(change.tasks[&0].attempt, first.attempt);
    assert!(change.tasks[&0].failed_on.is_empty());
    assert_eq!(effects.logs, [LogWrite::Reset(task_id)]);
    assert_eq!(status(&registry, host), HostStatus::Paused);
    schedule(&mut registry);
    assert_eq!(
        agent.try_recv().unwrap(),
        CoordinatorMessage::CancelTask {
            task_id,
            attempt: first.attempt
        }
    );
    assert!(agent.try_recv().is_err());
    assert_eq!(
        registry.report(
            conn,
            task_id,
            first.attempt,
            TaskUpdate::Log(vec!["stale".into()]),
            NOW
        ),
        Effects::default(),
    );
    assert!(registry.tick(NOW).events.is_empty());

    registry.paused_changed(conn, false);
    schedule(&mut registry);
    let second = assignment(&mut agent);
    assert_eq!((second.task_id, second.attempt), (task_id, 2));
    assert_eq!(
        registry.report(conn, task_id, first.attempt, TaskUpdate::Started, NOW),
        Effects::default(),
    );
    assert!(registry.accepts(conn, task_id, second.attempt));
    let effects = registry.disconnected(conn);
    let task = &effects.jobs[&job.id].tasks[&0];
    assert_eq!(
        (task.status, task.attempt),
        (TaskStatus::Queued, second.attempt)
    );
    assert!(task.failed_on.is_empty());
    assert_eq!(task.max_attempts, 3);
    assert_eq!(status(&registry, host), HostStatus::Offline);

    let mut agent = connect(&mut registry, ConnId(2), host, &[0], true, false);
    schedule(&mut registry);
    let third = assignment(&mut agent);
    assert_eq!(third.attempt, 3);
    let effects = registry.report(
        ConnId(2),
        third.task_id,
        third.attempt,
        TaskUpdate::Finished(TaskOutcome::Succeeded { outputs: vec![] }),
        NOW,
    );
    assert_eq!(effects.jobs[&job.id].job.status, JobStatus::Succeeded);
    assert_eq!(effects.jobs[&job.id].job.frames_done, 1);
}

#[test]
fn cancel_marks_active_and_queued_tasks_and_sends_the_old_attempt() {
    let mut registry = Registry::default();
    let mut agent = connect(&mut registry, ConnId(1), host_id(1), &[0], true, false);
    let job = render_job(&mut registry, "1-2", vec![], NOW.wall);
    schedule(&mut registry);
    let running = assignment(&mut agent);
    registry.report(
        ConnId(1),
        running.task_id,
        running.attempt,
        TaskUpdate::Started,
        NOW,
    );
    let effects = registry.cancel_job(&job, NOW.wall);
    let change = &effects.jobs[&job.id];
    assert_eq!(change.job.status, JobStatus::Cancelled);
    assert_eq!(change.job.finished_at, Some(NOW.wall));
    assert_eq!(
        change
            .tasks
            .values()
            .map(|task| task.status)
            .collect::<Vec<_>>(),
        vec![TaskStatus::Cancelled; 2]
    );
    assert_eq!(status(&registry, host_id(1)), HostStatus::Idle);

    let next = render_job(&mut registry, "7", vec![], NOW.wall);
    schedule(&mut registry);
    assert_eq!(
        agent.try_recv().unwrap(),
        CoordinatorMessage::CancelTask {
            task_id: running.task_id,
            attempt: running.attempt,
        }
    );
    assert_eq!(assignment(&mut agent).job_id, next.id);
    assert_eq!(
        registry.report(
            ConnId(1),
            running.task_id,
            running.attempt,
            TaskUpdate::Finished(TaskOutcome::Succeeded { outputs: vec![] }),
            NOW
        ),
        Effects::default()
    );
}

#[test]
fn a_full_agent_channel_leaves_the_task_queued() {
    let mut registry = Registry::default();
    let host = host_id(1);
    let mut agent = connect(&mut registry, ConnId(1), host, &[0], true, false);
    let job = render_job(&mut registry, "1", vec![], NOW.wall);
    for _ in 0..AGENT_QUEUE {
        registry.request_pause(host, &alice(), false).unwrap();
    }

    assert!(schedule(&mut registry).jobs.is_empty());
    assert_eq!(status(&registry, host), HostStatus::Idle);
    while agent.try_recv().is_ok() {}
    schedule(&mut registry);
    let task = assignment(&mut agent);
    assert_eq!((task.job_id, task.attempt), (job.id, 1));
}

#[test]
fn log_events_batch_lines_until_the_next_tick() {
    let mut registry = Registry::default();
    let mut agent = connect(&mut registry, ConnId(1), host_id(1), &[0], true, false);
    render_job(&mut registry, "1", vec![], NOW.wall);
    schedule(&mut registry);
    let task = assignment(&mut agent);

    for line in ["first", "second"] {
        let effects = registry.report(
            ConnId(1),
            task.task_id,
            task.attempt,
            TaskUpdate::Log(vec![line.into()]),
            NOW,
        );
        assert!(effects.events.is_empty());
    }
    assert_eq!(
        registry.tick(NOW).events,
        [BrowserEvent::TaskLog {
            task_id: task.task_id,
            lines: vec!["first".into(), "second".into()],
        }]
    );
    assert!(registry.tick(NOW).events.is_empty());
}

fn workload(registry: &mut Registry, spec: serde_json::Value, now: UnixMs) -> Job {
    workload_with_limit(registry, spec, now, 1)
}

fn workload_with_limit(
    registry: &mut Registry,
    spec: serde_json::Value,
    now: UnixMs,
    tasks_per_gpu: u32,
) -> Job {
    let entry = RenderJob::new(
        CreateJob {
            tasks_per_gpu,
            name: "compute".into(),
            spec: serde_json::from_value(spec).unwrap(),
            inputs: vec![],
            target_hosts: vec![],
        },
        alice(),
        now,
    )
    .unwrap();
    let job = entry.job.clone();
    registry.insert_job(entry);
    job
}

fn task_host(gpus: &[(u64, Option<&str>)]) -> HostSpec {
    let mut spec = spec("compute host");
    spec.gpus = gpus
        .iter()
        .enumerate()
        .map(|(index, &(vram_bytes, cuda_version))| GpuSpec {
            index: index as u32,
            uuid: format!("gpu-{index}"),
            name: "GPU".into(),
            vendor: GpuVendor::Nvidia,
            vram_bytes,
            driver_version: "1".into(),
            cuda_version: cuda_version.map(str::to_owned),
            power_limit_w: None,
        })
        .collect();
    spec
}

fn succeed(registry: &mut Registry, conn: ConnId, assignment: &TaskAssignment) -> Effects {
    registry.report(
        conn,
        assignment.task_id,
        assignment.attempt,
        TaskUpdate::Finished(TaskOutcome::Succeeded { outputs: vec![] }),
        NOW,
    )
}

#[test]
fn cpu_only_workloads_share_one_virtual_slot_on_a_host_with_no_gpus() {
    use serde_json::json;

    let mut registry = Registry::default();
    let conn = ConnId(1);
    let host = host_id(1);
    let mut spec = task_host(&[]);
    spec.capabilities.docker = true;
    let mut docker = connect_spec(&mut registry, conn, host, spec, false);
    let mut no_docker = connect_spec(&mut registry, ConnId(2), host_id(2), task_host(&[]), false);
    let mut paused = connect_spec(&mut registry, ConnId(3), host_id(3), task_host(&[]), true);

    for spec in [
        json!({"engine": "container", "image": "image", "use_gpu": true}),
        json!({"engine": "command", "script": "run", "min_vram_bytes": 1}),
        json!({"engine": "command", "script": "run", "min_cuda": "12.0"}),
        json!({"engine": "command", "script": "run", "whole_host": true}),
    ] {
        workload(&mut registry, spec, NOW.wall - 3);
    }
    let container = workload(
        &mut registry,
        json!({"engine": "container", "image": "image", "use_gpu": false, "tasks": 2}),
        NOW.wall - 2,
    );
    schedule(&mut registry);
    let first = assignment(&mut docker);
    assert_eq!((first.job_id, first.gpu_index), (container.id, 0));
    assert_eq!(status(&registry, host), HostStatus::Busy);
    for agent in [&mut docker, &mut no_docker, &mut paused] {
        assert!(agent.try_recv().is_err());
    }

    let progress = registry.report(
        conn,
        first.task_id,
        first.attempt,
        TaskUpdate::Progress {
            frames_done: 100,
            frame_progress: Some(0.5),
        },
        NOW,
    );
    let change = &progress.jobs[&container.id];
    assert_eq!(
        (change.job.frames_done, change.tasks[&0].frame_progress),
        (0, Some(0.5))
    );
    let finished = succeed(&mut registry, conn, &first);
    assert_eq!(finished.jobs[&container.id].job.tasks_succeeded, 1);
    schedule(&mut registry);
    let second = assignment(&mut docker);
    assert_eq!((second.job_id, second.gpu_index), (container.id, 0));
    let finished = succeed(&mut registry, conn, &second);
    let job = &finished.jobs[&container.id].job;
    assert_eq!(
        (job.status, job.frames_done, job.tasks_succeeded),
        (JobStatus::Succeeded, 0, 2)
    );

    let command = workload(
        &mut registry,
        json!({"engine": "command", "script": "run", "tasks": 3}),
        NOW.wall,
    );
    schedule(&mut registry);
    assert_eq!(assignment(&mut docker).job_id, command.id);
    assert_eq!(assignment(&mut no_docker).job_id, command.id);
    assert!(paused.try_recv().is_err());
    assert!(docker.try_recv().is_err());
    assert!(no_docker.try_recv().is_err());
}

#[test]
fn powershell_jobs_only_dispatch_to_agents_advertising_powershell() {
    use serde_json::json;

    let mut registry = Registry::default();
    let mut legacy = connect_spec(&mut registry, ConnId(1), host_id(1), task_host(&[]), false);
    let mut host = serde_json::to_value(task_host(&[])).unwrap();
    host["capabilities"]["shell"] = json!(false);
    host["capabilities"]["powershell"] = json!(true);
    let mut windows = connect_spec(
        &mut registry,
        ConnId(2),
        host_id(2),
        serde_json::from_value(host).unwrap(),
        false,
    );
    let script = workload(
        &mut registry,
        json!({"engine": "powershell", "script": "Write-Output 'hello'", "tasks": 2}),
        NOW.wall,
    );
    schedule(&mut registry);
    assert!(legacy.try_recv().is_err());
    let first = assignment(&mut windows);
    assert_eq!(first.job_id, script.id);
    let payload = serde_json::to_value(&first.payload).unwrap();
    assert_eq!(payload["engine"], "powershell");
    assert_eq!(payload["script"], "Write-Output 'hello'");
    assert_eq!(payload["task_index"], 0);
    assert_eq!(payload["task_count"], 2);

    succeed(&mut registry, ConnId(2), &first);
    schedule(&mut registry);
    let second = assignment(&mut windows);
    assert_eq!(
        serde_json::to_value(&second.payload).unwrap()["task_index"],
        1
    );
    succeed(&mut registry, ConnId(2), &second);

    let shell = workload(
        &mut registry,
        json!({"engine": "command", "script": "echo legacy", "tasks": 2}),
        NOW.wall + 1,
    );
    schedule(&mut registry);
    assert_eq!(assignment(&mut legacy).job_id, shell.id);
    assert!(windows.try_recv().is_err());
}

#[test]
fn shares_a_gpu_or_cpu_slot_only_with_tasks_from_the_same_job() {
    use serde_json::json;

    for gpus in [&[(16, None)][..], &[]] {
        let mut registry = Registry::default();
        let conn = ConnId(1);
        let host = host_id(1);
        let mut receiver = connect_spec(&mut registry, conn, host, task_host(gpus), false);
        let first = workload_with_limit(
            &mut registry,
            json!({"engine": "command", "script": "run", "tasks": 4}),
            NOW.wall,
            3,
        );

        schedule(&mut registry);
        let running = [
            assignment(&mut receiver),
            assignment(&mut receiver),
            assignment(&mut receiver),
        ];
        for (index, task) in running.iter().enumerate() {
            assert_eq!(
                (task.job_id, task.gpu_index, task.tasks_per_gpu),
                (first.id, 0, 3)
            );
            assert!(
                matches!(task.payload, TaskPayload::Command { task_index, .. } if task_index == index as u32)
            );
        }
        assert!(receiver.try_recv().is_err());

        let second = workload_with_limit(
            &mut registry,
            json!({"engine": "command", "script": "other"}),
            NOW.wall + 1,
            3,
        );
        succeed(&mut registry, conn, &running[0]);
        schedule(&mut registry);
        let fourth = assignment(&mut receiver);
        assert_eq!(fourth.job_id, first.id);

        for task in &running[1..] {
            succeed(&mut registry, conn, task);
            assert_eq!(status(&registry, host), HostStatus::Busy);
            schedule(&mut registry);
            assert!(receiver.try_recv().is_err());
        }
        succeed(&mut registry, conn, &fourth);
        assert_eq!(status(&registry, host), HostStatus::Idle);
        schedule(&mut registry);
        assert_eq!(assignment(&mut receiver).job_id, second.id);
    }
}

#[test]
fn unity_shards_fill_same_job_capacity_across_hosts() {
    use serde_json::json;

    let mut registry = Registry::default();
    let mut spec = task_host(&[(16, None)]);
    spec.engines.push(EngineInstall {
        engine: Engine::Unity,
        version: "6000.3.1f1".into(),
        path: "Unity".into(),
        source: Default::default(),
    });
    let mut first = connect_spec(&mut registry, ConnId(1), host_id(1), spec.clone(), false);
    let mut second = connect_spec(&mut registry, ConnId(2), host_id(2), spec, false);
    let job = workload_with_limit(
        &mut registry,
        json!({
            "engine": "unity", "project_dir": ".", "execute_method": "ScreenshotCapture.Run",
            "engine_version": "6000.3.1f1", "task_count": 4,
        }),
        NOW.wall,
        2,
    );

    schedule(&mut registry);
    for (receiver, indices) in [(&mut first, [0, 1]), (&mut second, [2, 3])] {
        for index in indices {
            let task = assignment(receiver);
            assert_eq!(
                (task.job_id, task.gpu_index, task.tasks_per_gpu),
                (job.id, 0, 2)
            );
            assert!(matches!(
                task.payload,
                TaskPayload::Unity { task_index, task_count: 4, .. } if task_index == index
            ));
        }
        assert!(receiver.try_recv().is_err());
    }
}

#[test]
fn only_no_graphics_unity_runs_on_a_host_with_no_gpus() {
    use serde_json::json;

    let unity = EngineInstall {
        engine: Engine::Unity,
        version: "6000.3.1f1".into(),
        path: "Unity".into(),
        source: Default::default(),
    };
    let mut registry = Registry::default();
    let mut spec = task_host(&[]);
    spec.engines.push(unity.clone());
    let mut cpu_host = connect_spec(&mut registry, ConnId(1), host_id(1), spec, false);
    let unity_job = |no_graphics| {
        json!({
            "engine": "unity", "project_dir": ".", "execute_method": "Build.Player",
            "no_graphics": no_graphics,
        })
    };

    let graphics = workload(&mut registry, unity_job(false), NOW.wall - 1);
    let headless = workload(&mut registry, unity_job(true), NOW.wall);
    schedule(&mut registry);
    let task = assignment(&mut cpu_host);
    assert_eq!((task.job_id, task.gpu_index), (headless.id, 0));
    assert!(cpu_host.try_recv().is_err());

    let mut spec = task_host(&[(16, None)]);
    spec.engines.push(unity);
    let mut gpu_host = connect_spec(&mut registry, ConnId(2), host_id(2), spec, false);
    schedule(&mut registry);
    assert_eq!(assignment(&mut gpu_host).job_id, graphics.id);
    assert!(cpu_host.try_recv().is_err());
}

#[test]
fn gpu_workloads_match_docker_vram_and_semantic_cuda_version() {
    use serde_json::json;

    let mut registry = Registry::default();
    let cards = &[
        (32, Some("12.9")),
        (8, Some("12.10")),
        (16, Some("12.10")),
        (32, None),
    ];
    let mut spec = task_host(cards);
    spec.capabilities.docker = true;
    spec.capabilities.docker_gpu = true;
    let mut matching = connect_spec(&mut registry, ConnId(3), host_id(3), spec.clone(), false);
    spec.capabilities.docker_gpu = false;
    let mut no_runtime = connect_spec(&mut registry, ConnId(2), host_id(2), spec.clone(), false);
    spec.capabilities.docker_gpu = true;
    spec.capabilities.docker = false;
    let mut no_daemon = connect_spec(&mut registry, ConnId(1), host_id(1), spec, false);
    let job = workload(
        &mut registry,
        json!({"engine": "container", "image": "image", "tasks": 2,
            "min_vram_bytes": 16, "min_cuda": "12.10"}),
        NOW.wall,
    );
    schedule(&mut registry);
    let task = assignment(&mut matching);
    assert_eq!((task.job_id, task.gpu_index), (job.id, 2));
    assert!(matching.try_recv().is_err());
    assert!(no_runtime.try_recv().is_err());
    assert!(no_daemon.try_recv().is_err());
}

#[test]
fn whole_host_requires_every_gpu_and_holds_the_host_until_cancellation() {
    use serde_json::json;

    let mut registry = Registry::default();
    let conn = ConnId(2);
    let host = host_id(2);
    let mut mixed = connect_spec(
        &mut registry,
        ConnId(1),
        host_id(1),
        task_host(&[(16, Some("12.10")), (8, Some("12.9"))]),
        false,
    );
    let mut matching = connect_spec(
        &mut registry,
        conn,
        host,
        task_host(&[(16, Some("12.10")), (16, Some("13.0"))]),
        false,
    );
    let single = json!({"engine": "command", "script": "run", "min_cuda": "13.0"});
    let regular = workload(&mut registry, single.clone(), NOW.wall);
    let whole = workload_with_limit(
        &mut registry,
        json!({"engine": "command", "script": "run", "tasks": 2, "whole_host": true,
            "min_vram_bytes": 16, "min_cuda": "12.10"}),
        NOW.wall + 1,
        3,
    );

    schedule(&mut registry);
    let regular_task = assignment(&mut matching);
    assert_eq!(regular_task.job_id, regular.id);
    assert!(schedule(&mut registry).jobs.is_empty());
    assert!(mixed.try_recv().is_err());
    assert!(matching.try_recv().is_err());
    succeed(&mut registry, conn, &regular_task);
    schedule(&mut registry);
    let whole_task = assignment(&mut matching);
    assert_eq!(whole_task.job_id, whole.id);
    assert_eq!(status(&registry, host), HostStatus::Busy);

    let waiting = workload(&mut registry, single, NOW.wall + 2);
    assert!(schedule(&mut registry).jobs.is_empty());
    registry.report(
        conn,
        whole_task.task_id,
        whole_task.attempt,
        TaskUpdate::Started,
        NOW,
    );
    assert!(schedule(&mut registry).jobs.is_empty());
    let effects = registry.cancel_job(&whole, NOW.wall);
    assert_eq!(effects.jobs[&whole.id].job.status, JobStatus::Cancelled);
    assert_eq!(status(&registry, host), HostStatus::Idle);
    schedule(&mut registry);
    assert_eq!(
        matching.try_recv().unwrap(),
        CoordinatorMessage::CancelTask {
            task_id: whole_task.task_id,
            attempt: whole_task.attempt
        },
    );
    assert_eq!(assignment(&mut matching).job_id, waiting.id);
}

#[test]
fn unreal_and_unity_match_engine_versions_and_report_workload_progress() {
    use serde_json::json;

    let mut registry = Registry::default();
    let mut good = task_host(&[(16, None)]);
    good.engines = vec![
        EngineInstall {
            engine: Engine::Unreal,
            version: "5.6.1".into(),
            path: "Unreal".into(),
            source: Default::default(),
        },
        EngineInstall {
            engine: Engine::Unity,
            version: "6000.3".into(),
            path: "Unity".into(),
            source: Default::default(),
        },
    ];
    let mut bad = good.clone();
    bad.engines[0].version = "5.5".into();
    bad.engines[1].version = "6000.2".into();
    let mut mismatched = connect_spec(&mut registry, ConnId(1), host_id(1), bad, false);
    let conn = ConnId(2);
    let mut matching = connect_spec(&mut registry, conn, host_id(2), good, false);

    let unreal = workload(
        &mut registry,
        json!({"engine": "unreal", "project_file": "file.uproject", "map": "map", "sequence": "seq",
            "config": "cfg", "engine_version": "5.6", "frames": "1-3", "chunk_size": 2}),
        NOW.wall,
    );
    let unity = workload(
        &mut registry,
        json!({"engine": "unity", "project_dir": ".", "execute_method": "Build.Run", "engine_version": "6000.3"}),
        NOW.wall + 1,
    );
    for frames_done in [2, 3] {
        schedule(&mut registry);
        let task = assignment(&mut matching);
        assert_eq!(task.job_id, unreal.id);
        let finished = succeed(&mut registry, conn, &task);
        assert_eq!(finished.jobs[&unreal.id].job.frames_done, frames_done);
    }
    schedule(&mut registry);
    let task = assignment(&mut matching);
    assert_eq!(task.job_id, unity.id);
    let finished = succeed(&mut registry, conn, &task);
    let job = &finished.jobs[&unity.id].job;
    assert_eq!(
        (job.status, job.frames_done, job.tasks_succeeded),
        (JobStatus::Succeeded, 0, 1)
    );
    assert!(mismatched.try_recv().is_err());
}

#[test]
fn gang_waits_for_distinct_eligible_hosts_with_free_capacity() {
    use serde_json::json;

    let mut registry = Registry::default();
    let mut gpu_host = task_host(&[(16, Some("12.4")), (16, Some("12.4"))]);
    gpu_host.capabilities.docker = true;
    gpu_host.capabilities.docker_gpu = true;
    let mut second = connect_spec(
        &mut registry,
        ConnId(2),
        host_id(2),
        gpu_host.clone(),
        false,
    );
    workload(
        &mut registry,
        json!({"engine": "command", "script": "hold", "whole_host": true}),
        NOW.wall - 2,
    );
    schedule(&mut registry);
    let blocking = assignment(&mut second);

    // Rank 0 has two free GPUs while rank 1's whole host is occupied.
    let mut master_host = gpu_host.clone();
    master_host.capabilities.tailscale_ip = Some("100.64.0.10".into());
    let mut first = connect_spec(&mut registry, ConnId(1), host_id(1), master_host, false);
    let mut mismatched = gpu_host.clone();
    mismatched.gpus[1].cuda_version = Some("11.0".into());
    let mut unsuitable = connect_spec(&mut registry, ConnId(3), host_id(3), mismatched, false);
    let mut paused = connect_spec(&mut registry, ConnId(4), host_id(4), gpu_host, true);
    let job = workload(
        &mut registry,
        json!({
            "engine": "distributed", "image": "trainer", "nodes": 2,
            "min_vram_bytes": 16, "min_cuda": "12.4"
        }),
        NOW.wall,
    );
    assert!(schedule(&mut registry).jobs.is_empty());
    assert!(first.try_recv().is_err());
    assert!(second.try_recv().is_err());
    assert!(unsuitable.try_recv().is_err());
    assert!(paused.try_recv().is_err());

    succeed(&mut registry, ConnId(2), &blocking);
    let effects = schedule(&mut registry);
    let change = &effects.jobs[&job.id];
    assert_eq!(change.tasks.len(), 2);
    assert_eq!(change.job.status, JobStatus::Running);
    for (rank, agent) in [&mut first, &mut second].into_iter().enumerate() {
        let assignment = assignment(agent);
        assert_eq!(
            change.tasks[&(rank as u32)].host,
            Some(host_id(rank as u128 + 1))
        );
        assert_eq!(assignment.attempt, 1);
        assert!(matches!(
            assignment.payload,
            TaskPayload::Distributed { node_rank, world_size: 2, master_addr, master_port: 29500, .. }
                if node_rank == rank as u32 && master_addr == "100.64.0.10"
        ));
    }
}

#[test]
fn gang_failure_pause_and_disconnect_cancel_siblings() {
    use serde_json::json;

    for (incident, terminal, rank_status) in [
        ("failure", JobStatus::Failed, TaskStatus::Failed),
        ("pause", JobStatus::Cancelled, TaskStatus::Cancelled),
        ("disconnect", JobStatus::Cancelled, TaskStatus::Cancelled),
    ] {
        let mut registry = Registry::default();
        let mut spec = task_host(&[]);
        spec.capabilities.docker = true;
        let mut first = connect_spec(&mut registry, ConnId(1), host_id(1), spec.clone(), false);
        let mut second = connect_spec(&mut registry, ConnId(2), host_id(2), spec, false);
        let job = workload(
            &mut registry,
            json!({"engine": "distributed", "image": "trainer", "nodes": 2, "use_gpu": false, "whole_host": false}),
            NOW.wall,
        );
        schedule(&mut registry);
        let rank_zero = assignment(&mut first);
        let rank_one = assignment(&mut second);
        assert_eq!(rank_zero.gpu_index, 0);
        assert!(
            matches!(&rank_one.payload, TaskPayload::Distributed { master_addr, .. } if master_addr == "127.0.0.1")
        );
        let report = |registry: &mut Registry, update| {
            registry.report(ConnId(1), rank_zero.task_id, rank_zero.attempt, update, NOW)
        };
        let effects = match incident {
            "failure" => report(
                &mut registry,
                TaskUpdate::Finished(TaskOutcome::Failed {
                    error: "rank crashed".into(),
                }),
            ),
            "pause" => {
                registry.paused_changed(ConnId(1), true);
                let effects = report(&mut registry, TaskUpdate::Reclaiming(NOW.wall + 60_000));
                assert_eq!(
                    effects.jobs[&job.id].tasks[&0].reclaim_deadline_at,
                    Some(NOW.wall + 60_000)
                );
                report(&mut registry, TaskUpdate::Finished(TaskOutcome::Cancelled))
            }
            _ => registry.disconnected(ConnId(1)),
        };
        let change = &effects.jobs[&job.id];
        assert_eq!(change.job.status, terminal);
        assert_eq!(change.tasks[&0].status, rank_status);
        assert_eq!(change.tasks[&0].reclaim_deadline_at, None);
        assert_eq!(change.tasks[&1].status, TaskStatus::Cancelled);
        assert!(schedule(&mut registry).jobs.is_empty());
        assert_eq!(
            second.try_recv().unwrap(),
            CoordinatorMessage::CancelTask {
                task_id: rank_one.task_id,
                attempt: rank_one.attempt
            }
        );
        assert!(second.try_recv().is_err());
    }
}

#[test]
fn disconnect_cancels_a_swarm_with_several_replicas_on_one_host() {
    use serde_json::json;

    let mut registry = Registry::default();
    let mut spec = task_host(&[(16, None), (16, None)]);
    spec.capabilities.docker = true;
    spec.capabilities.docker_gpu = true;
    let mut host = connect_spec(&mut registry, ConnId(1), host_id(1), spec, false);
    let job = workload(
        &mut registry,
        json!({"engine": "session", "runtime": "vllm", "image": "vllm", "port": 8000, "replicas": 2}),
        NOW.wall,
    );
    schedule(&mut registry);
    let first = assignment(&mut host);
    let second = assignment(&mut host);
    assert_ne!(first.gpu_index, second.gpu_index);

    let effects = registry.disconnected(ConnId(1));
    let change = &effects.jobs[&job.id];
    assert_eq!(change.job.status, JobStatus::Cancelled);
    assert_eq!(change.tasks[&0].status, TaskStatus::Cancelled);
    assert_eq!(change.tasks[&1].status, TaskStatus::Cancelled);
}
