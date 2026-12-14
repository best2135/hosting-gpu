//! Render job construction and task transitions. The registry owns active jobs.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    io::Read,
};

use protocol::{
    Artifact, CreateJob, EnvVar, HostId, InputFile, Job, JobId, JobSpec, JobStatus, OutputFile,
    ScriptJob, SessionRuntime, Task, TaskAssignment, TaskId, TaskOutcome, TaskPayload, TaskStatus, UnixMs,
    UserLogin,
};
use uuid::Uuid;

pub const JOB_HISTORY_MS: UnixMs = 7 * 24 * 60 * 60 * 1000;
const MAX_FRAMES: usize = 100_000;
const MAX_ATTEMPTS: u32 = 3;
// Reserve wire space for the rendezvous IP added after submission.
const MAX_IP_BYTES: usize = "ffff:ffff:ffff:ffff:ffff:ffff:255.255.255.255".len();

pub fn safe_relative(path: &str) -> bool {
    !path.contains(['\\', ':', '\0'])
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

fn parse_frames(ranges: &str) -> Result<Vec<i32>, &'static str> {
    fn number(s: &str) -> Result<i32, &'static str> {
        s.trim().parse().map_err(|_| "expected a frame number")
    }

    let mut spans = Vec::new();
    for range in ranges.split(',') {
        let range = range.trim();
        let from = usize::from(range.starts_with('-'));
        let (start, end) = match range.get(from..).and_then(|rest| rest.find('-')) {
            Some(separator) => {
                let separator = separator + from;
                (
                    number(&range[..separator])?,
                    number(&range[separator + 1..])?,
                )
            }
            None => {
                let frame = number(range)?;
                (frame, frame)
            }
        };
        if start > end {
            return Err("frame range is reversed");
        }
        spans.push((i64::from(start), i64::from(end)));
    }
    spans.sort_unstable();
    let mut frames = Vec::new();
    let mut next = i64::from(i32::MIN);
    for (start, end) in spans {
        let start = start.max(next);
        if start > end {
            continue;
        }
        if end - start + 1 > (MAX_FRAMES - frames.len()) as i64 {
            return Err("frame list exceeds 100000 frames");
        }
        frames.extend((start..=end).map(|frame| frame as i32));
        next = end + 1;
    }
    Ok(frames)
}

pub fn cuda_version(version: &str) -> Option<(u32, u32)> {
    fn digits(part: &str) -> Option<u32> {
        if part.bytes().all(|byte| byte.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    }

    let (major, minor) = version.split_once('.')?;
    Some((digits(major)?, digits(minor)?))
}

fn validate_batch(tasks: u32, env: &[EnvVar], min_cuda: Option<&str>) -> Result<(), &'static str> {
    if !(1..=1000).contains(&tasks) {
        return Err("tasks must be between 1 and 1000");
    }
    validate_constraints(env, min_cuda)
}

pub fn validate_constraints(env: &[EnvVar], min_cuda: Option<&str>) -> Result<(), &'static str> {
    if env
        .iter()
        .any(|var| var.key.is_empty() || var.key.contains(['=', '\0']))
    {
        return Err("env keys must be non-empty and cannot contain '=' or NUL");
    }
    if min_cuda.is_some_and(|version| cuda_version(version).is_none()) {
        return Err("min_cuda must be a major.minor CUDA version");
    }
    Ok(())
}

pub fn validate_image(image: &str) -> Result<(), &'static str> {
    if image.is_empty() || image.chars().any(|ch| ch.is_whitespace() || ch == '\0') {
        return Err("image must be non-empty and cannot contain whitespace or NUL");
    }
    Ok(())
}

fn validate_video(video_fps: Option<u32>, video_crf: Option<u8>) -> Result<(), &'static str> {
    if video_fps.is_some_and(|fps| !(1..=240).contains(&fps)) {
        return Err("video_fps must be between 1 and 240");
    }
    if video_crf.is_some_and(|crf| crf > 51) {
        return Err("video_crf must be between 0 and 51");
    }
    Ok(())
}

enum Split {
    Frames { frames: Vec<i32>, chunk_size: usize },
    Batch(u32),
}

impl Split {
    fn frames(frames: &str, chunk_size: u32) -> Result<Self, &'static str> {
        if chunk_size == 0 {
            return Err("chunk_size must be positive");
        }
        Ok(Self::Frames {
            frames: parse_frames(frames)?,
            chunk_size: chunk_size as usize,
        })
    }
}

fn task_plan(
    spec: &JobSpec,
    paths: &BTreeSet<&str>,
    submitter: &UserLogin,
) -> Result<(TaskPayload, Split), &'static str> {
    let plan = match spec {
        JobSpec::Blender {
            blend_file,
            scene,
            frames,
            chunk_size,
            format,
            device,
            render_engine,
            samples,
            resolution,
            python_script,
            video_fps,
            video_crf,
            ..
        } => {
            if !paths.contains(blend_file.as_str()) {
                return Err("blend_file must be among the inputs");
            }
            if *samples == Some(0) {
                return Err("samples must be positive");
            }
            if resolution.is_some_and(|[width, height]| width == 0 || height == 0) {
                return Err("resolution dimensions must be positive");
            }
            if render_engine
                .as_ref()
                .is_some_and(|engine| engine.trim().is_empty())
            {
                return Err("render_engine must be non-empty");
            }
            if python_script
                .as_deref()
                .is_some_and(|path| !paths.contains(path))
            {
                return Err("python_script must be a safe relative path among the inputs");
            }
            validate_video(*video_fps, *video_crf)?;
            (
                TaskPayload::Blender {
                    blend_file: blend_file.clone(),
                    scene: scene.clone(),
                    frames: Vec::new(),
                    format: format.clone(),
                    device: *device,
                    render_engine: render_engine.clone(),
                    samples: *samples,
                    resolution: *resolution,
                    python_script: python_script.clone(),
                },
                Split::frames(frames, *chunk_size)?,
            )
        }
        JobSpec::Command(job) | JobSpec::Powershell(job) => {
            let ScriptJob {
                script,
                env,
                tasks,
                min_cuda,
                whole_host,
                ..
            } = job;
            if script.trim().is_empty() {
                return Err("script must be non-empty");
            }
            validate_batch(*tasks, env, min_cuda.as_deref())?;
            let payload = if matches!(spec, JobSpec::Powershell(_)) {
                TaskPayload::Powershell {
                    script: script.clone(),
                    env: env.clone(),
                    task_index: tasks - 1,
                    task_count: *tasks,
                    whole_host: *whole_host,
                }
            } else {
                TaskPayload::Command {
                    script: script.clone(),
                    env: env.clone(),
                    task_index: tasks - 1,
                    task_count: *tasks,
                    whole_host: *whole_host,
                }
            };
            (payload, Split::Batch(*tasks))
        }
        JobSpec::Container {
            image,
            command,
            env,
            tasks,
            use_gpu,
            min_cuda,
            whole_host,
            ..
        } => {
            validate_image(image)?;
            validate_batch(*tasks, env, min_cuda.as_deref())?;
            (
                TaskPayload::Container {
                    image: image.clone(),
                    command: command.clone(),
                    env: env.clone(),
                    task_index: tasks - 1,
                    task_count: *tasks,
                    use_gpu: *use_gpu,
                    whole_host: *whole_host,
                },
                Split::Batch(*tasks),
            )
        }
        JobSpec::Session {
            runtime,
            image,
            command,
            env,
            port,
            persist_workspace,
            use_gpu,
            min_cuda,
            whole_host,
            replicas,
            ..
        } => {
            validate_image(image)?;
            validate_constraints(env, min_cuda.as_deref())?;
            if *port == 0 {
                return Err("port must be positive");
            }
            if !(1..=64).contains(replicas) {
                return Err("replicas must be between 1 and 64");
            }
            if *replicas > 1 && !matches!(runtime, SessionRuntime::Vllm | SessionRuntime::Custom) {
                return Err("replicas above 1 need a stateless vllm or custom session");
            }
            let mut token = [0; 32];
            File::open("/dev/urandom")
                .and_then(|mut file| file.read_exact(&mut token))
                .map_err(|_| "could not generate a session token")?;
            (
                TaskPayload::Session {
                    runtime: *runtime,
                    image: image.clone(),
                    command: command.clone(),
                    env: env.clone(),
                    port: *port,
                    persist_workspace: *persist_workspace,
                    owner: submitter.clone(),
                    // Each task gets its own path once its id exists. This one has the same length.
                    base_path: session_base_path(TaskId(Uuid::nil())),
                    auth_token: hex::encode(token),
                    use_gpu: *use_gpu,
                    whole_host: *whole_host,
                },
                Split::Batch(*replicas),
            )
        }
        JobSpec::Distributed {
            image,
            command,
            env,
            nodes,
            master_port,
            use_gpu,
            min_cuda,
            whole_host,
            ..
        } => {
            validate_image(image)?;
            validate_constraints(env, min_cuda.as_deref())?;
            if !(1..=64).contains(nodes) {
                return Err("nodes must be between 1 and 64");
            }
            if *master_port == 0 {
                return Err("master_port must be positive");
            }
            (
                TaskPayload::Distributed {
                    image: image.clone(),
                    command: command.clone(),
                    env: env.clone(),
                    node_rank: nodes - 1,
                    world_size: *nodes,
                    master_addr: String::new(),
                    master_port: *master_port,
                    use_gpu: *use_gpu,
                    whole_host: *whole_host,
                },
                Split::Batch(*nodes),
            )
        }
        JobSpec::Unreal {
            project_file,
            map,
            sequence,
            config,
            engine_version,
            frames,
            chunk_size,
            video_fps,
            video_crf,
            ..
        } => {
            if [project_file, map, sequence, config]
                .iter()
                .any(|value| value.trim().is_empty())
            {
                return Err("project_file, map, sequence, and config must be non-empty");
            }
            validate_video(*video_fps, *video_crf)?;
            // Recognize Windows host-local paths independently of the coordinator's OS.
            let bytes = project_file.as_bytes();
            let absolute = project_file.starts_with('/')
                || project_file.starts_with("\\\\")
                || matches!(bytes, [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
            if project_file.contains('\0')
                || ((!absolute || !paths.is_empty()) && !safe_relative(project_file))
            {
                return Err("project_file must be safe relative or host-local with no inputs");
            }
            (
                TaskPayload::Unreal {
                    project_file: project_file.clone(),
                    map: map.clone(),
                    sequence: sequence.clone(),
                    config: config.clone(),
                    engine_version: engine_version.clone(),
                    frames: Vec::new(),
                },
                Split::frames(frames, *chunk_size)?,
            )
        }
        JobSpec::Unity {
            task_count,
            project_dir,
            execute_method,
            build_target,
            engine_version,
            extra_args,
            no_graphics,
        } => {
            if !(1..=256).contains(task_count) {
                return Err("task_count must be between 1 and 256");
            }
            if project_dir != "." && !safe_relative(project_dir) {
                return Err("unsafe project_dir");
            }
            if execute_method.trim().is_empty() {
                return Err("execute_method must be non-empty");
            }
            (
                TaskPayload::Unity {
                    task_index: *task_count - 1,
                    task_count: *task_count,
                    project_dir: project_dir.clone(),
                    execute_method: execute_method.clone(),
                    build_target: build_target.clone(),
                    engine_version: engine_version.clone(),
                    extra_args: extra_args.clone(),
                    no_graphics: *no_graphics,
                },
                Split::Batch(*task_count),
            )
        }
    };
    Ok(plan)
}

fn frame_count(task: &Task) -> u32 {
    match &task.payload {
        TaskPayload::Blender { frames, .. } | TaskPayload::Unreal { frames, .. } => {
            frames.len() as u32
        }
        _ => 0,
    }
}

pub fn whole_host(spec: &JobSpec) -> bool {
    matches!(
        spec,
        JobSpec::Command(ScriptJob { whole_host: true, .. })
        | JobSpec::Powershell(ScriptJob { whole_host: true, .. })
        | JobSpec::Container {
            whole_host: true,
            ..
        } | JobSpec::Session {
            whole_host: true,
            ..
        } | JobSpec::Distributed {
            whole_host: true,
            ..
        }
    )
}

fn session_base_path(id: TaskId) -> String {
    format!("/sessions/{}", id.0)
}

pub fn live(task: &Task) -> bool {
    matches!(task.status, TaskStatus::Assigned | TaskStatus::Running)
}

pub fn single_attempt(payload: &TaskPayload) -> bool {
    matches!(
        payload,
        TaskPayload::Session { .. } | TaskPayload::Distributed { .. }
    )
}

pub fn requeue(task: &mut Task) {
    task.status = TaskStatus::Queued;
    task.host = None;
    task.gpu_index = None;
    task.started_at = None;
    task.frames_done = 0;
    task.frame_progress = None;
}

#[derive(Debug)]
pub struct RenderJob {
    pub job: Job,
    pub inputs: Vec<InputFile>,
    pub tasks: Vec<Task>,
    artifact_paths: BTreeSet<String>,
    queued: BTreeSet<usize>,
    active: usize,
}

impl RenderJob {
    pub fn new(
        request: CreateJob,
        submitter: UserLogin,
        now: UnixMs,
    ) -> Result<Self, &'static str> {
        if !(1..=8).contains(&request.tasks_per_gpu) {
            return Err("tasks_per_gpu must be between 1 and 8");
        }
        let paths: BTreeSet<_> = request
            .inputs
            .iter()
            .map(|input| input.rel_path.as_str())
            .collect();
        if paths.iter().any(|path| !safe_relative(path)) {
            return Err("unsafe input rel_path");
        }
        if paths.len() != request.inputs.len() {
            return Err("duplicate input rel_path");
        }
        if paths.iter().any(|path| {
            path.match_indices('/')
                .any(|(at, _)| paths.contains(&path[..at]))
        }) {
            return Err("input rel_path is also used as a directory");
        }

        let id = JobId(Uuid::new_v4());
        let (template, split) = task_plan(&request.spec, &paths, &submitter)?;
        let rendezvous_bytes = if matches!(template, TaskPayload::Distributed { .. }) {
            MAX_IP_BYTES
        } else {
            0
        };
        // The template has an empty frame list or the largest batch index.
        // Serialize shared inputs once, reserving space for any attempt and GPU index.
        let sample = TaskAssignment {
            tasks_per_gpu: request.tasks_per_gpu,
            task_id: TaskId(Uuid::nil()),
            job_id: id,
            attempt: u32::MAX,
            gpu_index: u32::MAX,
            inputs: request.inputs.clone(),
            payload: template,
        };
        let message = protocol::CoordinatorMessage::AssignTask { assignment: sample };
        let base_size = serde_json::to_vec(&message)
            .expect("serializable assignment")
            .len();
        let protocol::CoordinatorMessage::AssignTask { assignment: sample } = message else {
            unreachable!();
        };
        let limit = protocol::MAX_MESSAGE_BYTES;
        if base_size + rendezvous_bytes > limit {
            return Err("task assignment exceeds the message limit");
        }

        let template = sample.payload;
        let (payloads, frames_total): (Vec<TaskPayload>, u32) = match split {
            Split::Frames { frames, chunk_size } => {
                for chunk in frames.chunks(chunk_size) {
                    let frame_bytes = chunk
                        .iter()
                        .map(|frame| frame.to_string().len())
                        .sum::<usize>()
                        + chunk.len()
                        - 1;
                    if base_size + frame_bytes > limit {
                        return Err("task assignment exceeds the message limit");
                    }
                }
                let payloads = frames
                    .chunks(chunk_size)
                    .map(|chunk| {
                        let mut payload = template.clone();
                        match &mut payload {
                            TaskPayload::Blender { frames, .. }
                            | TaskPayload::Unreal { frames, .. } => {
                                *frames = chunk.to_vec();
                            }
                            _ => unreachable!("frame payload"),
                        }
                        payload
                    })
                    .collect();
                (payloads, frames.len() as u32)
            }
            Split::Batch(count) => {
                let payloads = (0..count)
                    .map(|index| {
                        let mut payload = template.clone();
                        match &mut payload {
                            TaskPayload::Command { task_index, .. }
                            | TaskPayload::Powershell { task_index, .. }
                            | TaskPayload::Container { task_index, .. }
                            | TaskPayload::Unity { task_index, .. } => {
                                *task_index = index;
                            }
                            TaskPayload::Distributed { node_rank, .. } => *node_rank = index,
                            TaskPayload::Session { .. } => {}
                            _ => unreachable!("batch payload"),
                        }
                        payload
                    })
                    .collect();
                (payloads, 0)
            }
        };
        let tasks: Vec<_> = payloads
            .into_iter()
            .enumerate()
            .map(|(index, mut payload)| {
                let task_id = TaskId(Uuid::new_v4());
                if let TaskPayload::Session { base_path, .. } = &mut payload {
                    *base_path = session_base_path(task_id);
                }
                Task {
                    id: task_id,
                    job_id: id,
                    index: index as u32,
                    max_attempts: if single_attempt(&payload) {
                        1
                    } else {
                        MAX_ATTEMPTS
                    },
                    payload,
                    status: TaskStatus::Queued,
                    attempt: 0,
                    host: None,
                    gpu_index: None,
                    frames_done: 0,
                    frame_progress: None,
                    failed_on: Vec::new(),
                    error: None,
                    started_at: None,
                    finished_at: None,
                    endpoint_url: None,
                    reclaim_deadline_at: None,
                }
            })
            .collect();
        let job = Job {
            tasks_per_gpu: request.tasks_per_gpu,
            id,
            name: request.name,
            submitter,
            spec: request.spec,
            target_hosts: request.target_hosts,
            status: JobStatus::Queued,
            tasks_total: tasks.len() as u32,
            tasks_succeeded: 0,
            frames_total,
            frames_done: 0,
            error: None,
            created_at: now,
            finished_at: None,
        };
        Ok(Self::load(job, request.inputs, tasks, BTreeSet::new()))
    }

    pub fn load(
        job: Job,
        inputs: Vec<InputFile>,
        tasks: Vec<Task>,
        artifact_paths: BTreeSet<String>,
    ) -> Self {
        Self {
            queued: tasks
                .iter()
                .enumerate()
                .filter(|(_, task)| task.status == TaskStatus::Queued)
                .map(|(index, _)| index)
                .collect(),
            active: tasks.iter().filter(|task| live(task)).count(),
            artifact_paths,
            job,
            inputs,
            tasks,
        }
    }

    fn roll_up(&mut self, now: UnixMs) {
        if self.job.finished_at.is_some() {
            return;
        }
        self.job.status = if self.job.tasks_succeeded == self.job.tasks_total {
            self.job.finished_at = Some(now);
            JobStatus::Succeeded
        } else if self.active > 0 || self.job.tasks_succeeded > 0 {
            JobStatus::Running
        } else {
            JobStatus::Queued
        };
    }

    pub fn queued(&self) -> impl Iterator<Item = &Task> {
        self.queued.iter().map(|&index| &self.tasks[index])
    }

    pub fn key(&self) -> JobKey {
        (self.job.created_at, self.job.id)
    }
}

pub type JobKey = (UnixMs, JobId);

#[derive(Debug, PartialEq)]
pub struct JobChange {
    pub job: Job,
    pub tasks: BTreeMap<u32, Task>,
    pub artifacts: Vec<Artifact>,
}

#[derive(Debug, Default)]
pub struct Jobs {
    pub entries: BTreeMap<JobKey, RenderJob>,
    tasks: HashMap<TaskId, (JobKey, usize)>,
    slots: BTreeMap<(HostId, u32), SlotTasks>,
}

#[derive(Debug)]
struct SlotTasks {
    job: JobId,
    tasks: BTreeSet<TaskId>,
}

#[derive(Debug, Clone, Copy)]
pub struct SlotOccupancy {
    pub job: JobId,
    pub count: u32,
}

fn slot(task: &Task) -> Option<(HostId, u32)> {
    live(task).then(|| {
        (
            task.host.expect("assigned host"),
            task.gpu_index.expect("assigned GPU"),
        )
    })
}

impl Jobs {
    pub fn insert(&mut self, job: RenderJob) {
        let key = job.key();
        for task in &job.tasks {
            self.tasks.insert(task.id, (key, task.index as usize));
            if let Some(slot) = slot(task) {
                Self::insert_slot_task(&mut self.slots, slot, task.job_id, task.id);
            }
        }
        self.entries.insert(key, job);
    }

    pub fn task(&self, id: TaskId) -> Option<&Task> {
        let &(key, index) = self.tasks.get(&id)?;
        Some(&self.entries[&key].tasks[index])
    }

    fn insert_slot_task(
        slots: &mut BTreeMap<(HostId, u32), SlotTasks>,
        slot: (HostId, u32),
        job: JobId,
        task: TaskId,
    ) {
        let active = slots.entry(slot).or_insert_with(|| SlotTasks {
            job,
            tasks: BTreeSet::new(),
        });
        debug_assert_eq!(active.job, job);
        active.tasks.insert(task);
    }

    pub fn occupancy(&self, host: HostId, gpu: u32) -> Option<SlotOccupancy> {
        self.slots.get(&(host, gpu)).map(|slot| SlotOccupancy {
            job: slot.job,
            count: slot.tasks.len() as u32,
        })
    }

    pub fn host_tasks(&self, host: HostId) -> impl Iterator<Item = TaskId> + '_ {
        self.slots
            .range((host, 0)..=(host, u32::MAX))
            .flat_map(|(_, slot)| slot.tasks.iter().copied())
    }

    pub fn host_reserved(&self, host: HostId) -> bool {
        self.host_tasks(host).next().is_some_and(|id| {
            let key = self.key_for_task(id);
            whole_host(&self.entries[&key].job.spec)
        })
    }

    pub fn active_tasks(&self) -> impl Iterator<Item = &Task> {
        self.slots
            .values()
            .flat_map(|slot| &slot.tasks)
            .map(|&id| self.task(id).expect("assigned task"))
    }

    pub fn mutate(
        &mut self,
        id: TaskId,
        now: UnixMs,
        changes: &mut BTreeMap<JobId, JobChange>,
        update: impl FnOnce(&mut Task),
    ) {
        let (key, index) = self.tasks[&id];
        let entry = self.entries.get_mut(&key).expect("task's active job");
        let task = &mut entry.tasks[index];
        let before = (task.status, task.frames_done, slot(task));
        update(task);
        if !live(task) {
            task.endpoint_url = None;
            task.reclaim_deadline_at = None;
        }

        let after_slot = slot(task);
        if before.2 != after_slot {
            if let Some(key) = before.2 {
                let active = self.slots.get_mut(&key).expect("assigned slot");
                active.tasks.remove(&id);
                if active.tasks.is_empty() {
                    self.slots.remove(&key);
                }
                entry.active -= 1;
            }
            if let Some(key) = after_slot {
                Self::insert_slot_task(&mut self.slots, key, task.job_id, id);
                entry.active += 1;
            }
        }
        if task.status == TaskStatus::Queued {
            entry.queued.insert(index);
        } else {
            entry.queued.remove(&index);
        }
        entry.job.frames_done = entry.job.frames_done - before.1 + task.frames_done;
        if before.0 != TaskStatus::Succeeded && task.status == TaskStatus::Succeeded {
            entry.job.tasks_succeeded += 1;
        }
        let changed = task.clone();
        entry.roll_up(now);
        let change = changes.entry(key.1).or_insert_with(|| JobChange {
            job: entry.job.clone(),
            tasks: BTreeMap::new(),
            artifacts: Vec::new(),
        });
        change.job = entry.job.clone();
        change.tasks.insert(changed.index, changed);
    }

    pub fn end(
        &mut self,
        key: JobKey,
        status: JobStatus,
        now: UnixMs,
        changes: &mut BTreeMap<JobId, JobChange>,
    ) {
        let entry = self.entries.get_mut(&key).expect("ending active job");
        entry.job.status = status;
        entry.job.finished_at = Some(now);
        let pending: Vec<_> = entry
            .tasks
            .iter()
            .filter(|task| {
                matches!(
                    task.status,
                    TaskStatus::Queued | TaskStatus::Assigned | TaskStatus::Running
                )
            })
            .map(|task| task.id)
            .collect();
        for id in pending {
            self.mutate(id, now, changes, |task| {
                task.status = TaskStatus::Cancelled;
                task.frame_progress = None;
                task.finished_at = Some(now);
            });
        }
        let change = changes.get_mut(&key.1).expect("ended job changed");
        change.job = self.entries[&key].job.clone();
    }

    pub fn output_path_conflicts(&self, id: TaskId, outputs: &[OutputFile]) -> bool {
        let key = self.key_for_task(id);
        let paths = &self.entries[&key].artifact_paths;
        outputs
            .iter()
            .any(|output| paths.contains(&output.rel_path))
    }

    pub fn key_for_task(&self, id: TaskId) -> JobKey {
        self.tasks[&id].0
    }

    pub fn remove_finished(&mut self, job: &Job) {
        if job.finished_at.is_some()
            && let Some(entry) = self.entries.remove(&(job.created_at, job.id))
        {
            for task in entry.tasks {
                self.tasks.remove(&task.id);
            }
        }
    }

    pub fn finish(
        &mut self,
        id: TaskId,
        host: HostId,
        outcome: TaskOutcome,
        now: UnixMs,
        changes: &mut BTreeMap<JobId, JobChange>,
    ) {
        let key = self.key_for_task(id);
        match outcome {
            TaskOutcome::Succeeded { outputs } => {
                self.entries
                    .get_mut(&key)
                    .expect("active job")
                    .artifact_paths
                    .extend(outputs.iter().map(|output| output.rel_path.clone()));
                self.mutate(id, now, changes, |task| {
                    task.status = TaskStatus::Succeeded;
                    task.frames_done = frame_count(task);
                    task.frame_progress = None;
                    task.finished_at = Some(now);
                });
                changes.get_mut(&key.1).expect("task changed").artifacts = outputs
                    .into_iter()
                    .map(|output| Artifact {
                        task_id: id,
                        rel_path: output.rel_path,
                        frame: output.frame,
                        hash: output.hash,
                        size_bytes: output.size_bytes,
                    })
                    .collect();
            }
            TaskOutcome::Failed { error } => {
                self.mutate(id, now, changes, |task| {
                    task.failed_on.push(host);
                    task.error = Some(error.clone());
                    task.frame_progress = None;
                    if task.failed_on.len() < task.max_attempts as usize {
                        requeue(task);
                    } else {
                        task.status = TaskStatus::Failed;
                        task.finished_at = Some(now);
                    }
                });
                if self.task(id).expect("task changed").status == TaskStatus::Failed {
                    self.entries.get_mut(&key).expect("active job").job.error = Some(error);
                    self.end(key, JobStatus::Failed, now, changes);
                }
            }
            TaskOutcome::Cancelled => unreachable!("the registry handles local pause"),
        }
    }
}

pub fn progress(task: &mut Task, frames_done: u32, frame_progress: Option<f32>) {
    let done = frames_done.min(frame_count(task));
    if done >= task.frames_done {
        task.frames_done = done;
        task.frame_progress = frame_progress.map(|value| value.clamp(0.0, 1.0));
    }
}

#[derive(Debug)]
pub enum TaskUpdate {
    Started,
    Progress {
        frames_done: u32,
        frame_progress: Option<f32>,
    },
    Log(Vec<String>),
    Endpoint(String),
    Reclaiming(UnixMs),
    Finished(TaskOutcome),
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::{Value, json};

    fn request(spec: Value) -> CreateJob {
        serde_json::from_value(json!({
            "name": "workload",
            "spec": spec,
            "inputs": [],
            "target_hosts": []
        }))
        .unwrap()
    }

    fn blender() -> CreateJob {
        let mut request = request(json!({
            "engine": "blender",
            "blend_file": "scene.blend",
            "frames": "1,3-5",
            "chunk_size": 3,
            "format": "PNG",
            "device": "cpu",
            "render_engine": "CYCLES",
            "samples": 32,
            "resolution": [640, 480],
            "python_script": "scripts/setup.py"
        }));
        request.inputs = ["scene.blend", "scripts/setup.py"]
            .map(|path| InputFile {
                rel_path: path.into(),
                hash: protocol::BlobHash("0".repeat(64)),
                size_bytes: 0,
            })
            .into();
        request
    }

    fn build(request: CreateJob) -> Result<RenderJob, &'static str> {
        RenderJob::new(request, UserLogin("alice".into()), 0)
    }

    #[test]
    fn session_and_distributed_submissions_are_validated_and_single_attempt() {
        let session =
            json!({"engine": "session", "runtime": "jupyter", "image": "notebook", "port": 8888});
        let distributed = json!({"engine": "distributed", "image": "trainer", "nodes": 3});
        for (spec, overrides) in [
            (&session, vec![("port", json!(0))]),
            (
                &distributed,
                vec![
                    ("nodes", json!(0)),
                    ("nodes", json!(65)),
                    ("master_port", json!(0)),
                ],
            ),
        ] {
            for (field, value) in overrides.into_iter().chain([
                ("image", json!("")),
                ("image", json!("bad image")),
                ("image", json!("bad\0image")),
                ("env", json!([{"key": "BAD=KEY", "value": ""}])),
                ("min_cuda", json!("12")),
            ]) {
                let mut invalid = spec.clone();
                invalid[field] = value;
                assert!(build(request(invalid)).is_err(), "accepted invalid {field}");
            }
        }

        let notebook = build(request(session.clone())).unwrap();
        assert_eq!(
            (notebook.job.frames_total, notebook.job.tasks_total),
            (0, 1)
        );
        let task = &notebook.tasks[0];
        assert_eq!(task.max_attempts, 1);
        let TaskPayload::Session {
            owner,
            base_path,
            auth_token,
            ..
        } = &task.payload
        else {
            panic!("expected a session task");
        };
        assert_eq!(owner, &notebook.job.submitter);
        assert_eq!(base_path, &format!("/sessions/{}", task.id.0));
        assert_eq!(auth_token.len(), 64);
        assert!(
            auth_token
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
        let second = build(request(session)).unwrap();
        assert!(
            matches!(&second.tasks[0].payload, TaskPayload::Session { auth_token: token, .. } if token != auth_token)
        );

        let cluster = build(request(distributed)).unwrap();
        assert_eq!((cluster.job.frames_total, cluster.job.tasks_total), (0, 3));
        for (rank, task) in cluster.tasks.iter().enumerate() {
            assert_eq!((task.index, task.max_attempts), (rank as u32, 1));
            assert!(matches!(
                &task.payload,
                TaskPayload::Distributed { node_rank, world_size: 3, master_addr, master_port: 29500, .. }
                    if *node_rank == rank as u32 && master_addr.is_empty()
            ));
        }
    }

    #[test]
    fn session_replicas_share_a_token_with_their_own_base_paths() {
        let vllm = json!({"engine": "session", "runtime": "vllm", "image": "vllm", "port": 8000});
        let mut swarm = vllm.clone();
        swarm["replicas"] = json!(3);
        let swarm = build(request(swarm)).unwrap();
        assert_eq!(swarm.job.tasks_total, 3);
        let tokens: BTreeSet<_> = swarm
            .tasks
            .iter()
            .map(|task| {
                assert_eq!(task.max_attempts, 1);
                let TaskPayload::Session {
                    base_path,
                    auth_token,
                    ..
                } = &task.payload
                else {
                    panic!("expected a session task");
                };
                assert_eq!(base_path, &format!("/sessions/{}", task.id.0));
                auth_token
            })
            .collect();
        assert_eq!(tokens.len(), 1);

        for (runtime, replicas) in [("vllm", 0), ("vllm", 65), ("jupyter", 2), ("comfy_ui", 2)] {
            let mut invalid = vllm.clone();
            invalid["runtime"] = json!(runtime);
            invalid["replicas"] = json!(replicas);
            assert!(
                build(request(invalid)).is_err(),
                "accepted {replicas} {runtime} replicas"
            );
        }
    }

    #[test]
    fn blender_chunks_frames_and_carries_render_overrides() {
        let entry = build(blender()).unwrap();
        assert_eq!((entry.job.frames_total, entry.job.tasks_total), (4, 2));
        assert_eq!(
            serde_json::to_value(&entry.tasks[0].payload).unwrap(),
            json!({
                "engine": "blender", "blend_file": "scene.blend", "scene": null,
                "frames": [1, 3, 4], "format": "PNG", "device": "cpu",
                "render_engine": "CYCLES", "samples": 32, "resolution": [640, 480],
                "python_script": "scripts/setup.py",
            })
        );
        assert!(
            matches!(&entry.tasks[1].payload, TaskPayload::Blender { frames, .. } if frames == &[5])
        );
    }

    #[test]
    fn workload_splits_produce_engine_specific_payloads() {
        for (spec, mut expected) in [
            (
                json!({"engine": "command", "script": "echo hello", "tasks": 3, "whole_host": true}),
                json!({"engine": "command", "script": "echo hello", "env": [], "task_count": 3, "whole_host": true}),
            ),
            (
                json!({"engine": "container", "image": "example:v1", "command": ["run"], "tasks": 3,
                    "env": [{"key": "KEY", "value": "value"}], "use_gpu": false}),
                json!({"engine": "container", "image": "example:v1", "command": ["run"], "task_count": 3,
                    "env": [{"key": "KEY", "value": "value"}], "use_gpu": false, "whole_host": false}),
            ),
        ] {
            let entry = build(request(spec)).unwrap();
            assert_eq!((entry.job.frames_total, entry.job.tasks_total), (0, 3));
            for (index, task) in entry.tasks.iter().enumerate() {
                expected["task_index"] = json!(index);
                assert_eq!(serde_json::to_value(&task.payload).unwrap(), expected);
            }
        }

        let entry = build(request(json!({
            "engine": "unreal", "project_file": "p/main.uproject", "map": "/Game/Main",
            "sequence": "shot", "config": "preset", "engine_version": "5.6",
            "frames": "5,1-2", "chunk_size": 2,
        })))
        .unwrap();
        assert_eq!((entry.job.frames_total, entry.job.tasks_total), (3, 2));
        for (task, frames) in entry.tasks.iter().zip([json!([1, 2]), json!([5])]) {
            assert_eq!(
                serde_json::to_value(&task.payload).unwrap(),
                json!({
                    "engine": "unreal", "project_file": "p/main.uproject", "map": "/Game/Main",
                    "sequence": "shot", "config": "preset", "engine_version": "5.6", "frames": frames,
                })
            );
        }

        let unity = json!({
            "engine": "unity", "project_dir": ".", "execute_method": "Build.Run",
            "build_target": "Linux64", "engine_version": "6000.3", "extra_args": ["-quit"],
            "no_graphics": false, "task_count": 3,
        });
        let entry = build(request(unity.clone())).unwrap();
        assert_eq!((entry.job.frames_total, entry.job.tasks_total), (0, 3));
        for task in &entry.tasks {
            let mut expected = unity.clone();
            expected["task_index"] = json!(task.index);
            assert_eq!(serde_json::to_value(&task.payload).unwrap(), expected);
        }
    }

    #[test]
    fn invalid_workload_fields_are_rejected_at_submission() {
        for count in [0, 257] {
            let invalid = request(json!({
                "engine": "unity", "project_dir": ".", "execute_method": "Build.Run",
                "task_count": count,
            }));
            assert_eq!(
                build(invalid).unwrap_err(),
                "task_count must be between 1 and 256"
            );
        }
        for limit in [0, 9] {
            let mut invalid = request(json!({"engine": "command", "script": "run"}));
            invalid.tasks_per_gpu = limit;
            assert_eq!(
                build(invalid).unwrap_err(),
                "tasks_per_gpu must be between 1 and 8"
            );
        }
        let blender = blender();
        for (field, value) in [
            ("samples", json!(0)),
            ("resolution", json!([0, 10])),
            ("resolution", json!([10, 0])),
            ("render_engine", json!(" ")),
            ("python_script", json!("../setup.py")),
            ("python_script", json!("missing.py")),
            ("video_fps", json!(0)),
            ("video_fps", json!(241)),
            ("video_crf", json!(52)),
        ] {
            let mut spec = serde_json::to_value(&blender.spec).unwrap();
            spec[field] = value.clone();
            let mut invalid = request(spec);
            invalid.inputs = blender.inputs.clone();
            assert!(build(invalid).is_err(), "{field} = {value}");
        }
        for spec in [
            json!({"engine": "command", "script": " "}),
            json!({"engine": "container", "image": ""}),
            json!({"engine": "container", "image": "image tag"}),
            json!({"engine": "container", "image": "image\0tag"}),
            json!({"engine": "unity", "project_dir": "../project", "execute_method": "Build.Run"}),
            json!({"engine": "unity", "project_dir": ".", "execute_method": ""}),
        ] {
            assert!(build(request(spec.clone())).is_err(), "{spec}");
        }

        for valid in [
            json!({"engine": "command", "script": "run"}),
            json!({"engine": "container", "image": "example:v1"}),
        ] {
            for (field, value) in [
                ("tasks", json!(0)),
                ("tasks", json!(1001)),
                ("min_cuda", json!("12")),
                ("min_cuda", json!("12.1.0")),
                ("min_cuda", json!("+12.1")),
                ("env", json!([{"key": "", "value": ""}])),
                ("env", json!([{"key": "KEY=VALUE", "value": ""}])),
                ("env", json!([{"key": "KEY\0", "value": ""}])),
            ] {
                let mut invalid = valid.clone();
                invalid[field] = value;
                assert!(build(request(invalid.clone())).is_err(), "{invalid}");
            }
        }

        let unreal = json!({
            "engine": "unreal", "project_file": "p/main.uproject", "map": "map",
            "sequence": "shot", "config": "preset", "frames": "1-2", "chunk_size": 2,
        });
        for (field, value) in [
            ("project_file", json!("")),
            ("project_file", json!("../main.uproject")),
            ("map", json!("")),
            ("sequence", json!("")),
            ("config", json!("")),
            ("frames", json!("2-1")),
            ("chunk_size", json!(0)),
            ("video_fps", json!(0)),
            ("video_fps", json!(241)),
            ("video_crf", json!(52)),
        ] {
            let mut invalid = unreal.clone();
            invalid[field] = value;
            assert!(build(request(invalid.clone())).is_err(), "{invalid}");
        }
        for path in ["/projects/main.uproject", r"C:\projects\main.uproject"] {
            let mut host_local = unreal.clone();
            host_local["project_file"] = json!(path);
            let mut request = request(host_local);
            assert!(build(request.clone()).is_ok());
            request.inputs.push(blender.inputs[0].clone());
            assert!(build(request).is_err());
        }
    }

    #[test]
    fn every_variant_checks_the_serialized_assignment_size() {
        let huge = "\"".repeat(protocol::MAX_MESSAGE_BYTES / 2);
        let mut blender = blender();
        let JobSpec::Blender { scene, .. } = &mut blender.spec else {
            panic!("expected Blender spec");
        };
        *scene = Some(huge.clone());

        for oversized in [
            blender,
            request(json!({"engine": "command", "script": huge})),
            request(json!({"engine": "powershell", "script": huge})),
            request(json!({"engine": "container", "image": "example:v1", "command": [huge]})),
            request(
                json!({"engine": "unreal", "project_file": "main.uproject", "map": huge,
                "sequence": "shot", "config": "preset", "frames": "1", "chunk_size": 1}),
            ),
            request(
                json!({"engine": "unity", "project_dir": ".", "execute_method": "Build.Run",
                "extra_args": [huge]}),
            ),
            request(
                json!({"engine": "unreal", "project_file": "main.uproject", "map": "map",
                "sequence": "shot", "config": "preset", "frames": "1-100000", "chunk_size": 100000}),
            ),
        ] {
            assert_eq!(
                build(oversized).unwrap_err(),
                "task assignment exceeds the message limit"
            );
        }
    }

    #[test]
    fn frame_lists_are_sorted_deduplicated_and_bounded() {
        assert_eq!(
            parse_frames("20, 5-10, 1,5").unwrap(),
            vec![1, 5, 6, 7, 8, 9, 10, 20]
        );
        assert_eq!(parse_frames("1-100000").unwrap().len(), 100_000);
        for invalid in [
            "",
            "1,",
            "3-1",
            "1-100001",
            "0,1-100000",
            "1-2147483647",
            "a",
        ] {
            assert!(parse_frames(invalid).is_err(), "{invalid:?}");
        }
    }
}
