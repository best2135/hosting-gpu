# AI workloads design notes

hosting-gpu can lend GPUs for AI work the way Colab does, in two forms. Both reuse the phase 2 job system. This is internal tooling for friends, so there are no quotas, session limits or extra sandboxing.

## Batch jobs

A batch job is a container image, a command, input files and a VRAM requirement. One host runs it, and the submitter gets the outputs and logs back. It is one more `JobSpec` variant next to Blender, Unreal and Unity:

```rust
Container {
    image: String,          // such as "pytorch/pytorch:2.9.0-cuda12.8-cudnn9-runtime"
    command: Vec<String>,
    min_vram_bytes: u64,
    min_cuda: Option<String>,
    whole_host: bool,       // reserve every GPU on the host
}
```

The scheduler places it only on a GPU with enough free VRAM and a driver new enough for `min_cuda`. Both values are already in `HostSpec`.

## Interactive sessions

A session is a task that holds a GPU until the user stops it. The agent starts a container from a ready-made image with PyTorch, CUDA and JupyterLab. The user's `/workspace` is a per-user volume on that host and survives between sessions.

The user reaches Jupyter through the coordinator, which proxies the connection to the agent over the tailnet. The dashboard gets an "Open notebook" button and shows the session's GPU, VRAM and runtime next to the host's live telemetry.

There is no time limit and no idle shutdown. The dashboard shows how long each session has run and its current GPU use, so friends can see who is holding what.

## Inference swarms

A vLLM or custom session can ask for several replicas. The coordinator runs that many identical containers on whichever GPUs are free, each holding the same model, and serves them behind one URL, `/swarms/{job_id}/`. Each request goes to the replica with the fewest requests in flight. That splits an inference workload across friends' GPUs without a separate load balancer.

Swarms are only for stateless HTTP servers. A notebook or ComfyUI graph lives in one container, so those stay single. The replicas share one job, so stopping the job, or a replica failing, stops them all. The API contract is in `docs/phase-4-api.md`.

## Owner takes the GPU back

Renders stop instantly when an owner pauses. AI work gets 60 seconds: the agent sends SIGTERM, waits 60 s, then kills the container. The notebook shows a banner telling the user to save to `/workspace`.

## Caches

Each host keeps a model and dataset cache volume (Hugging Face cache and a `/datasets` folder), mounted into every container. Containers have normal internet access, so `pip install` and model downloads work.

## Build order

1. Phase 2: Blender batch. It builds containers, file transfer and logs.
2. Phase 2.5: container batch jobs, VRAM and CUDA matching, and the cache volumes.
3. Phase 3: interactive sessions, the Jupyter proxy, the reclaim grace period and per-user workspaces.
