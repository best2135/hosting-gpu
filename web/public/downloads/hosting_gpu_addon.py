bl_info = {
    "name": "hosting-gpu Render Farm",
    "author": "hosting-gpu",
    "version": (0, 3, 0),
    "blender": (4, 0, 0),
    "location": "Properties > Render Properties > hosting-gpu Farm",
    "description": "Submit the current Blender scene to a hosting-gpu coordinator with SHA-256 blob deduplication.",
    "category": "Render",
}

import hashlib
import json
import os
import tempfile
import urllib.error
import urllib.parse
import urllib.request
import webbrowser

import bpy
from bpy.props import BoolProperty, EnumProperty, IntProperty, PointerProperty, StringProperty
from bpy.types import Operator, Panel, PropertyGroup


CHUNK_BYTES = 1024 * 1024  # 1 MiB


def _sha256_file(path: str) -> tuple[str, int]:
    """Compute SHA-256 hex digest and byte length of a file."""
    hasher = hashlib.sha256()
    total = 0
    with open(path, "rb") as fh:
        while True:
            buf = fh.read(CHUNK_BYTES)
            if not buf:
                break
            hasher.update(buf)
            total += len(buf)
    return hasher.hexdigest(), total


def _http_json(url: str, method: str, payload: dict) -> dict:
    body = json.dumps(payload).encode("utf-8")
    req = urllib.request.Request(
        url,
        data=body,
        method=method,
        headers={"Content-Type": "application/json", "Accept": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=120) as resp:
            raw = resp.read().decode("utf-8")
            return json.loads(raw) if raw else {}
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"HTTP {exc.code} from {url}: {detail or exc.reason}") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"Could not reach coordinator at {url}: {exc.reason}") from exc


def _http_put_file(url: str, path: str, size_bytes: int) -> None:
    with open(path, "rb") as fh:
        data = fh.read()
    req = urllib.request.Request(
        url,
        data=data,
        method="PUT",
        headers={
            "Content-Type": "application/octet-stream",
            "Content-Length": str(size_bytes),
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=600) as resp:
            if resp.status not in (200, 201):
                raise RuntimeError(f"Unexpected upload status {resp.status} for {url}")
    except urllib.error.HTTPError as exc:
        detail = exc.read().decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"Blob upload failed ({exc.code}): {detail or exc.reason}") from exc
    except urllib.error.URLError as exc:
        raise RuntimeError(f"Blob upload failed: {exc.reason}") from exc


class HostingGpuSettings(PropertyGroup):
    coordinator_url: StringProperty(
        name="Coordinator URL",
        description="Base URL of your hosting-gpu coordinator",
        default="http://127.0.0.1:7420",
    )
    job_name: StringProperty(
        name="Job Name",
        description="Display name on the farm (defaults to .blend filename or scene name)",
        default="",
    )
    use_scene_frames: BoolProperty(
        name="Use Scene Frame Range",
        description="Submit the active scene's start-end frame range",
        default=True,
    )
    frames: StringProperty(
        name="Frames",
        description="Custom frame list such as 1-250 or 1,5-10,20",
        default="1-100",
    )
    chunk_size: IntProperty(
        name="Chunk Size",
        description="Number of frames rendered per task",
        default=10,
        min=1,
        max=10000,
    )
    device: EnumProperty(
        name="Cycles Device",
        description="Compute backend requested on each farm host",
        items=[
            ("AUTO", "Auto", "Pick the fastest GPU backend available on each host"),
            ("OPTIX", "OptiX", "NVIDIA OptiX raytracing"),
            ("CUDA", "CUDA", "NVIDIA CUDA"),
            ("HIP", "HIP", "AMD HIP"),
            ("METAL", "Metal", "Apple Metal"),
            ("CPU", "CPU", "CPU fallback"),
        ],
        default="AUTO",
    )
    output_format: EnumProperty(
        name="Format",
        description="Output image format",
        items=[
            ("PNG", "PNG", "Lossless PNG frames"),
            ("JPEG", "JPEG", "Compressed JPEG frames"),
            ("OPEN_EXR", "OpenEXR", "High dynamic range OpenEXR frames"),
        ],
        default="PNG",
    )
    render_engine: EnumProperty(
        name="Render Engine",
        description="Optional render engine override on farm hosts",
        items=[
            ("DEFAULT", "File Default", "Keep the render engine saved in the .blend file"),
            ("CYCLES", "Cycles", "Force Cycles"),
            ("BLENDER_EEVEE", "EEVEE", "Force Blender EEVEE"),
        ],
        default="DEFAULT",
    )
    samples: IntProperty(
        name="Samples Override",
        description="Override Cycles sample count (0 keeps the file's setting)",
        default=0,
        min=0,
        max=65536,
    )
    pack_external_data: BoolProperty(
        name="Pack External Data",
        description="Pack external textures and assets into the uploaded copy before submitting",
        default=True,
    )
    encode_video: BoolProperty(
        name="Encode MP4 Video",
        description="Assemble finished frames into output.mp4 on the coordinator via ffmpeg",
        default=False,
    )
    video_crf: IntProperty(
        name="MP4 Quality (CRF)",
        description="H.264 CRF quality (0 lossless - 51 worst) when Encode MP4 Video is enabled",
        default=18,
        min=0,
        max=51,
    )
    last_job_id: StringProperty(
        name="Last Job ID",
        default="",
    )
    last_job_url: StringProperty(
        name="Last Job URL",
        default="",
    )
    last_status: StringProperty(
        name="Last Status",
        default="",
    )


class HOSTING_GPU_OT_submit(Operator):
    bl_idname = "hosting_gpu.submit_job"
    bl_label = "Submit to hosting-gpu"
    bl_description = "Pack, hash, upload (if needed), and submit the active scene to hosting-gpu"

    def execute(self, context):
        scene = context.scene
        settings = scene.hosting_gpu
        base_url = settings.coordinator_url.strip().rstrip("/")
        if not base_url:
            self.report({"ERROR"}, "Coordinator URL cannot be empty.")
            return {"CANCELLED"}

        if settings.use_scene_frames:
            frames_str = f"{scene.frame_start}-{scene.frame_end}"
        else:
            frames_str = settings.frames.strip()
        if not frames_str:
            self.report({"ERROR"}, "Frame range cannot be empty.")
            return {"CANCELLED"}

        blend_path = bpy.data.filepath
        blend_name = os.path.basename(blend_path) if blend_path else f"{scene.name or 'untitled'}.blend"
        if not blend_name.lower().endswith(".blend"):
            blend_name = f"{blend_name}.blend"
        job_name = settings.job_name.strip() or blend_name

        tmp_dir = tempfile.mkdtemp(prefix="hosting_gpu_")
        tmp_blend = os.path.join(tmp_dir, blend_name)

        try:
            if settings.pack_external_data:
                try:
                    bpy.ops.file.pack_all()
                except RuntimeError as exc:
                    self.report({"WARNING"}, f"Pack external data warning: {exc}")

            bpy.ops.wm.save_as_mainfile(filepath=tmp_blend, copy=True)

            digest, size_bytes = _sha256_file(tmp_blend)
            missing_resp = _http_json(
                f"{base_url}/api/blobs/missing",
                "POST",
                {"hashes": [digest]},
            )
            missing_hashes = set(missing_resp.get("hashes", []))

            uploaded = False
            if digest in missing_hashes:
                _http_put_file(
                    f"{base_url}/api/blobs/{urllib.parse.quote(digest, safe='')}",
                    tmp_blend,
                    size_bytes,
                )
                uploaded = True

            render_engine_override = None if settings.render_engine == "DEFAULT" else settings.render_engine
            samples_override = settings.samples if settings.samples > 0 else None
            encode_video = bool(settings.encode_video)
            scene_fps = max(1, min(240, int(round(scene.render.fps / (scene.render.fps_base or 1.0)))))

            create_job_payload = {
                "name": job_name,
                "spec": {
                    "engine": "blender",
                    "blend_file": blend_name,
                    "scene": scene.name or None,
                    "frames": frames_str,
                    "chunk_size": int(settings.chunk_size),
                    "format": settings.output_format,
                    "device": settings.device.lower(),
                    "render_engine": render_engine_override,
                    "samples": samples_override,
                    "resolution": None,
                    "python_script": None,
                    "encode_video": encode_video,
                    "video_fps": scene_fps if encode_video else None,
                    "video_crf": int(settings.video_crf) if encode_video else None,
                },
                "inputs": [
                    {
                        "rel_path": blend_name,
                        "hash": digest,
                        "size_bytes": size_bytes,
                    }
                ],
                "target_hosts": [],
            }

            job = _http_json(f"{base_url}/api/jobs", "POST", create_job_payload)
            job_id = str(job.get("id", ""))
            job_url = f"{base_url}/jobs/{job_id}" if job_id else f"{base_url}/jobs"

            settings.last_job_id = job_id
            settings.last_job_url = job_url
            cache_note = "uploaded blob" if uploaded else "reused cached blob"
            settings.last_status = f"Submitted ({cache_note})"

            self.report({"INFO"}, f"hosting-gpu job submitted: {job_id} ({job_url})")
            return {"FINISHED"}
        except Exception as exc:
            settings.last_status = f"Error: {exc}"
            self.report({"ERROR"}, str(exc))
            return {"CANCELLED"}
        finally:
            try:
                if os.path.exists(tmp_blend):
                    os.remove(tmp_blend)
                os.rmdir(tmp_dir)
            except OSError:
                pass


class HOSTING_GPU_OT_open_job(Operator):
    bl_idname = "hosting_gpu.open_job"
    bl_label = "Open Job in Browser"
    bl_description = "Open the last submitted hosting-gpu job page in your default browser"

    def execute(self, context):
        url = context.scene.hosting_gpu.last_job_url.strip()
        if not url:
            self.report({"WARNING"}, "No job URL recorded yet.")
            return {"CANCELLED"}
        webbrowser.open(url)
        return {"FINISHED"}


class HOSTING_GPU_PT_farm(Panel):
    bl_label = "hosting-gpu Farm"
    bl_idname = "HOSTING_GPU_PT_farm"
    bl_space_type = "PROPERTIES"
    bl_region_type = "WINDOW"
    bl_context = "render"

    def draw(self, context):
        layout = self.layout
        scene = context.scene
        settings = scene.hosting_gpu

        layout.use_property_split = True
        layout.use_property_decorate = False

        col = layout.column(align=True)
        col.prop(settings, "coordinator_url")
        col.prop(settings, "job_name")

        layout.separator()

        col = layout.column(align=True)
        col.prop(settings, "use_scene_frames")
        if settings.use_scene_frames:
            row = col.row()
            row.enabled = False
            row.label(text=f"Scene range: {scene.frame_start}-{scene.frame_end}")
        else:
            col.prop(settings, "frames")
        col.prop(settings, "chunk_size")

        layout.separator()

        col = layout.column(align=True)
        col.prop(settings, "device")
        col.prop(settings, "output_format")
        col.prop(settings, "render_engine")
        col.prop(settings, "samples")

        layout.separator()

        col = layout.column(align=True)
        col.prop(settings, "pack_external_data")
        col.prop(settings, "encode_video")
        if settings.encode_video:
            col.prop(settings, "video_crf")

        layout.separator()

        row = layout.row(align=True)
        row.scale_y = 1.35
        row.operator("hosting_gpu.submit_job", icon="RENDER_ANIMATION")

        if settings.last_job_id or settings.last_status:
            box = layout.box()
            if settings.last_status:
                box.label(text=settings.last_status)
            if settings.last_job_id:
                box.label(text=f"Job ID: {settings.last_job_id}")
            if settings.last_job_url:
                box.operator("hosting_gpu.open_job", icon="URL")


CLASSES = (
    HostingGpuSettings,
    HOSTING_GPU_OT_submit,
    HOSTING_GPU_OT_open_job,
    HOSTING_GPU_PT_farm,
)


def register():
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    bpy.types.Scene.hosting_gpu = PointerProperty(type=HostingGpuSettings)


def unregister():
    if hasattr(bpy.types.Scene, "hosting_gpu"):
        del bpy.types.Scene.hosting_gpu
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)


if __name__ == "__main__":
    register()
