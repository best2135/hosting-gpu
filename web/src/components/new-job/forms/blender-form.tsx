import { Clapperboard } from "lucide-react"
import { Disclosure } from "@/components/ui/collapsible"
import { Field, FieldGrid } from "@/components/ui/field"
import { Input, NativeSelect } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import type { InputBlobCandidate } from "@/lib/upload"
import { Segmented, VideoEncodingFields } from "../fields"
import { isBlendPath, parseBlender, type BlenderDraft, type DraftFormProps } from "../model"
import { DEVICES, FORMATS, RENDER_ENGINES } from "../presets"

export function BlenderForm({
  draft,
  patch,
  disabled,
  files,
  taskCount,
}: DraftFormProps<BlenderDraft> & { files: readonly InputBlobCandidate[]; taskCount: number | null }) {
  const parsed = parseBlender(draft)
  const blendFiles = files.filter((f) => isBlendPath(f.relPath))
  const pyFiles = files.filter((f) => f.relPath.toLowerCase().endsWith(".py"))
  const overrides = [
    draft.scene.trim() && `scene ${draft.scene.trim()}`,
    draft.renderEngine !== "DEFAULT" && RENDER_ENGINES.find((e) => e.id === draft.renderEngine)?.label,
    draft.samples.trim() && `${draft.samples.trim()} samples`,
    (draft.resWidth.trim() || draft.resHeight.trim()) && `${draft.resWidth || "?"}×${draft.resHeight || "?"}`,
    draft.pythonScript && "pre-script",
  ].filter(Boolean)

  return (
    <SectionCard title="Render settings" icon={<Clapperboard />} bodyClassName="gap-5">
      <FieldGrid>
        <Field label="Entry .blend file" htmlFor="blend-entry" className="sm:col-span-2">
          <NativeSelect
            id="blend-entry"
            value={draft.blendFile}
            disabled={disabled || blendFiles.length === 0}
            onChange={(event) => patch({ blendFile: event.target.value })}
            className="font-mono text-xs"
          >
            {blendFiles.length === 0 && <option value="">Add a .blend file below</option>}
            {blendFiles.map((f) => (
              <option key={f.relPath} value={f.relPath}>
                {f.relPath}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field
          label="Frames"
          htmlFor="job-frames"
          error={parsed.frames.ok ? null : parsed.frames.error}
          hint={
            parsed.frames.ok &&
            `${parsed.frames.count} ${parsed.frames.count === 1 ? "frame" : "frames"}${
              taskCount !== null ? ` · ${taskCount} ${taskCount === 1 ? "task" : "tasks"}` : ""
            }`
          }
        >
          <Input
            id="job-frames"
            value={draft.frames}
            disabled={disabled}
            placeholder="1-250 or 1,5-10,20"
            aria-invalid={!parsed.frames.ok}
            onChange={(event) => patch({ frames: event.target.value })}
            className="font-mono"
          />
        </Field>
        <Field label="Chunk size" htmlFor="job-chunk-size" aside="frames per task">
          <Input
            id="job-chunk-size"
            type="number"
            min={1}
            step={1}
            value={draft.chunk}
            disabled={disabled}
            aria-invalid={parsed.chunk === null}
            onChange={(event) => patch({ chunk: event.target.value })}
          />
        </Field>
        <Field label="Output format">
          <Segmented
            value={draft.format}
            options={FORMATS}
            onChange={(format) => patch({ format })}
            disabled={disabled}
            label="Output format"
          />
        </Field>
        <Field label="Cycles device">
          <Segmented
            value={draft.device}
            options={DEVICES}
            onChange={(device) => patch({ device })}
            disabled={disabled}
            label="Cycles device"
          />
        </Field>
      </FieldGrid>

      <div>
        <Disclosure title="Render overrides" summary={overrides.length > 0 ? overrides.join(" · ") : "Using .blend defaults"}>
          <FieldGrid>
            <Field label="Render engine">
              <Segmented
                value={draft.renderEngine}
                options={RENDER_ENGINES}
                onChange={(renderEngine) => patch({ renderEngine })}
                disabled={disabled}
                label="Render engine override"
              />
            </Field>
            <Field label="Scene" htmlFor="job-scene" optional>
              <Input
                id="job-scene"
                value={draft.scene}
                disabled={disabled}
                placeholder="Active scene"
                onChange={(event) => patch({ scene: event.target.value })}
              />
            </Field>
            <Field label="Samples" htmlFor="job-samples" optional>
              <Input
                id="job-samples"
                type="number"
                min={1}
                step={1}
                value={draft.samples}
                disabled={disabled}
                placeholder="File default"
                aria-invalid={!parsed.samplesValid}
                onChange={(event) => patch({ samples: event.target.value })}
              />
            </Field>
            <Field label="Resolution" aside="px" optional>
              <div className="flex items-center gap-2">
                <Input
                  type="number"
                  min={1}
                  step={1}
                  value={draft.resWidth}
                  disabled={disabled}
                  placeholder="1920"
                  aria-label="Resolution width"
                  aria-invalid={!parsed.resolutionValid}
                  onChange={(event) => patch({ resWidth: event.target.value })}
                />
                <span aria-hidden className="text-xs text-muted-foreground">×</span>
                <Input
                  type="number"
                  min={1}
                  step={1}
                  value={draft.resHeight}
                  disabled={disabled}
                  placeholder="1080"
                  aria-label="Resolution height"
                  aria-invalid={!parsed.resolutionValid}
                  onChange={(event) => patch({ resHeight: event.target.value })}
                />
              </div>
            </Field>
            <Field label="Pre-render Python script" htmlFor="blend-py" optional className="sm:col-span-2">
              <NativeSelect
                id="blend-py"
                value={draft.pythonScript}
                disabled={disabled || pyFiles.length === 0}
                onChange={(event) => patch({ pythonScript: event.target.value })}
                className="font-mono text-xs"
              >
                <option value="">{pyFiles.length === 0 ? "Upload a .py file to enable" : "None"}</option>
                {pyFiles.map((f) => (
                  <option key={f.relPath} value={f.relPath}>
                    {f.relPath}
                  </option>
                ))}
              </NativeSelect>
            </Field>
          </FieldGrid>
        </Disclosure>
        <div className="border-t border-border">
          <VideoEncodingFields idPrefix="blender" video={draft.video} onChange={(video) => patch({ video })} disabled={disabled} />
        </div>
      </div>
    </SectionCard>
  )
}
