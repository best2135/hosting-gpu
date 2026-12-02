//! Render job construction and task transitions. The registry owns active jobs.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use protocol::{
    Artifact, CreateJob, HostId, InputFile, Job, JobId, JobSpec, JobStatus, OutputFile, Task,
    TaskAssignment, TaskId, TaskOutcome, TaskPayload, TaskStatus, UnixMs, UserLogin,
};
use uuid::Uuid;

pub const JOB_HISTORY_MS: UnixMs = 7 * 24 * 60 * 60 * 1000;
const MAX_FRAMES: usize = 100_000;
const MAX_ATTEMPTS: u32 = 3;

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

fn frame_count(task: &Task) -> u32 {
    let TaskPayload::Blender { frames, .. } = &task.payload;
    frames.len() as u32
}

pub fn live(task: &Task) -> bool {
    matches!(task.status, TaskStatus::Assigned | TaskStatus::Running)
}

pub fn requeue(task: &mut Task) {
    task.status = TaskStatus::Queued;
    task.attempt += 1;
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
        let JobSpec::Blender {
            blend_file,
            scene,
            frames,
            chunk_size,
            format,
            device,
        } = &request.spec;
        let frames = parse_frames(frames)?;
        if *chunk_size == 0 {
            return Err("chunk_size must be positive");
        }
        let paths: BTreeSet<_> = request
            .inputs
            .iter()
            .map(|input| input.rel_path.as_str())
            .collect();
        if paths.iter().any(|path| !safe_relative(path)) {
            return Err("unsafe input rel_path");
        }
        if !paths.contains(blend_file.as_str()) {
            return Err("blend_file must be among the inputs");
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
        let payload = |frames| TaskPayload::Blender {
            blend_file: blend_file.clone(),
            scene: scene.clone(),
            frames,
            format: format.clone(),
            device: *device,
        };
        // Leave space for the largest possible attempt and GPU index. The agent
        // cannot receive a message beyond the WebSocket protocol cap.
        let sample = TaskAssignment {
            task_id: TaskId(Uuid::nil()),
            job_id: id,
            attempt: u32::MAX,
            gpu_index: u32::MAX,
            inputs: request.inputs.clone(),
            payload: payload(Vec::new()),
        };
        let base_size =
            serde_json::to_vec(&protocol::CoordinatorMessage::AssignTask { assignment: sample })
                .expect("serializable assignment")
                .len();
        for chunk in frames.chunks(*chunk_size as usize) {
            let frame_bytes = chunk
                .iter()
                .map(|frame| frame.to_string().len())
                .sum::<usize>()
                + chunk.len()
                - 1;
            if base_size + frame_bytes > protocol::MAX_MESSAGE_BYTES {
                return Err("task assignment exceeds the message limit");
            }
        }
        let tasks: Vec<_> = frames
            .chunks(*chunk_size as usize)
            .enumerate()
            .map(|(index, frames)| Task {
                id: TaskId(Uuid::new_v4()),
                job_id: id,
                index: index as u32,
                payload: payload(frames.to_vec()),
                status: TaskStatus::Queued,
                attempt: 0,
                max_attempts: MAX_ATTEMPTS,
                host: None,
                gpu_index: None,
                frames_done: 0,
                frame_progress: None,
                failed_on: Vec::new(),
                error: None,
                started_at: None,
                finished_at: None,
            })
            .collect();
        let job = Job {
            id,
            name: request.name,
            submitter,
            spec: request.spec,
            target_hosts: request.target_hosts,
            status: JobStatus::Queued,
            tasks_total: tasks.len() as u32,
            tasks_succeeded: 0,
            frames_total: frames.len() as u32,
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
    slots: BTreeMap<(HostId, u32), TaskId>,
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
                self.slots.insert(slot, task.id);
            }
        }
        self.entries.insert(key, job);
    }

    pub fn task(&self, id: TaskId) -> Option<&Task> {
        let &(key, index) = self.tasks.get(&id)?;
        Some(&self.entries[&key].tasks[index])
    }

    pub fn occupied(&self, host: HostId, gpu: u32) -> bool {
        self.slots.contains_key(&(host, gpu))
    }

    pub fn host_tasks(&self, host: HostId) -> impl Iterator<Item = TaskId> + '_ {
        self.slots
            .range((host, 0)..=(host, u32::MAX))
            .map(|(_, &task)| task)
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

        if let Some(key) = before.2 {
            self.slots.remove(&key);
            entry.active -= 1;
        }
        if let Some(key) = slot(task) {
            self.slots.insert(key, id);
            entry.active += 1;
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
    Finished(TaskOutcome),
}

#[cfg(test)]
mod tests {
    use super::*;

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
