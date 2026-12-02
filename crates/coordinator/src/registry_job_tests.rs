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
            name: "Render test".into(),
            spec: JobSpec::Blender {
                blend_file: "scene.blend".into(),
                scene: None,
                frames: frames.into(),
                chunk_size: 1,
                format: "PNG".into(),
                device: CyclesDevice::Cpu,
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
    let (admission, _) = registry
        .admit(
            Hello {
                owner: alice(),
                host_id: host,
                spec,
                paused,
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
    } = &first.payload;
    let TaskPayload::Blender {
        frames: second_frames,
        ..
    } = &second.payload;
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
    assert!(second.attempt > first.attempt);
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
    assert_eq!(change.tasks[&0].attempt, first.attempt + 1);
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
    assert_eq!(second.task_id, task_id);
    let effects = registry.disconnected(conn);
    let task = &effects.jobs[&job.id].tasks[&0];
    assert_eq!(
        (task.status, task.attempt),
        (TaskStatus::Queued, second.attempt + 1)
    );
    assert!(task.failed_on.is_empty());
    assert_eq!(task.max_attempts, 3);
    assert_eq!(status(&registry, host), HostStatus::Offline);

    let mut agent = connect(&mut registry, ConnId(2), host, &[0], true, false);
    schedule(&mut registry);
    let third = assignment(&mut agent);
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
