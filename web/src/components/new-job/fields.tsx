import { Plus, Sparkles, Trash2 } from "lucide-react"
import { useRef, type ReactNode } from "react"
import { Button } from "@/components/ui/button"
import { Field, FieldGrid, SwitchField } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import { cn } from "@/lib/utils"
import { parseShellArgs } from "@/lib/workloads"
import {
  MAX_TASKS_PER_GPU,
  isEnvKeyInvalid,
  parseWholeNumber,
  parseGpuConstraints,
  parseVideoCrf,
  parseVideoFps,
  type EnvRow,
  type GpuConstraintsDraft,
  type VideoDraft,
} from "./model"
import { VIDEO_CRF_PRESETS, VIDEO_FPS_PRESETS, type Preset } from "./presets"

/** Task count plus how many of those tasks may share one GPU. */
export function ParallelTaskFields({
  idPrefix,
  tasks,
  perGpu,
  maxTasks,
  disabled,
  perGpuDisabled,
  onChange,
}: {
  idPrefix: string
  tasks: string
  perGpu: string
  maxTasks: number
  disabled?: boolean
  /** Whole-host tasks take every GPU, so they can't share one. */
  perGpuDisabled?: boolean
  onChange: (patch: { tasks?: string; perGpu?: string }) => void
}) {
  return (
    <FieldGrid>
      <Field label="Parallel tasks" htmlFor={`${idPrefix}-tasks`} aside={`1–${maxTasks}`}>
        <Input
          id={`${idPrefix}-tasks`}
          type="number"
          min={1}
          max={maxTasks}
          step={1}
          value={tasks}
          disabled={disabled}
          aria-invalid={parseWholeNumber(tasks, 1, maxTasks) === null}
          onChange={(event) => onChange({ tasks: event.target.value })}
        />
      </Field>
      <Field
        label="Tasks per GPU"
        htmlFor={`${idPrefix}-per-gpu`}
        aside={`1–${MAX_TASKS_PER_GPU}`}
        hint={
          perGpuDisabled
            ? "Whole-host tasks use every GPU, so they run one at a time."
            : "Run several of these tasks side by side on one GPU. Use 2–3 for light work such as screenshots or small voice models."
        }
      >
        <Input
          id={`${idPrefix}-per-gpu`}
          type="number"
          min={1}
          max={MAX_TASKS_PER_GPU}
          step={1}
          value={perGpuDisabled ? "1" : perGpu}
          disabled={disabled || perGpuDisabled}
          aria-invalid={!perGpuDisabled && parseWholeNumber(perGpu, 1, MAX_TASKS_PER_GPU) === null}
          onChange={(event) => onChange({ perGpu: event.target.value })}
        />
      </Field>
    </FieldGrid>
  )
}

export function Segmented<T extends string>({
  value,
  options,
  onChange,
  disabled,
  label,
  className,
}: {
  value: T | null
  options: ReadonlyArray<{ id: T; label: ReactNode }>
  onChange: (next: T) => void
  disabled?: boolean
  label: string
  className?: string
}) {
  return (
    <ToggleGroup
      variant="outline"
      size="sm"
      spacing={0}
      value={value === null ? [] : [value]}
      disabled={disabled}
      onValueChange={(next: string[]) => {
        const option = options.find((o) => o.id === next[0])
        if (option) onChange(option.id)
      }}
      aria-label={label}
      className={cn("flex-wrap", className)}
    >
      {options.map((option) => (
        <ToggleGroupItem key={option.id} value={option.id} className="px-2.5 tabular">
          {option.label}
        </ToggleGroupItem>
      ))}
    </ToggleGroup>
  )
}

export function PresetPicker<P extends Preset>({
  presets,
  onApply,
  disabled,
}: {
  presets: readonly P[]
  onApply: (preset: P) => void
  disabled: boolean
}) {
  return (
    <div className="flex flex-col gap-2">
      <span className="inline-flex items-center gap-1.5 text-xs font-medium text-foreground/80">
        <Sparkles aria-hidden className="size-3 text-brand" />
        Start from a template
      </span>
      <div className="flex flex-wrap gap-1.5">
        {presets.map((preset) => (
          <Button
            key={preset.id}
            type="button"
            variant="outline"
            size="xs"
            disabled={disabled}
            onClick={() => onApply(preset)}
            className="rounded-full px-2.5"
          >
            {preset.label}
          </Button>
        ))}
      </div>
    </div>
  )
}

export function ArgvPreview({ raw }: { raw: string }) {
  const args = parseShellArgs(raw)
  if (args.length === 0) return null
  return (
    <span className="block truncate font-mono text-[11px]" title={JSON.stringify(args)}>
      argv[{args.length}] {JSON.stringify(args)}
    </span>
  )
}

export function GpuConstraintsFields({
  idPrefix,
  gpu,
  onChange,
  disabled,
  wholeHostDisabled,
  wholeHostDescription,
}: {
  idPrefix: string
  gpu: GpuConstraintsDraft
  onChange: (next: GpuConstraintsDraft) => void
  disabled: boolean
  wholeHostDisabled?: boolean
  wholeHostDescription: string
}) {
  const parsed = parseGpuConstraints(gpu)
  return (
    <>
      <FieldGrid>
        <Field label="Min VRAM per GPU" htmlFor={`${idPrefix}-vram`} aside="GiB">
          <Input
            id={`${idPrefix}-vram`}
            type="number"
            min={0}
            step={1}
            value={gpu.minVramGb}
            disabled={disabled}
            placeholder="Any"
            aria-invalid={!parsed.vramValid}
            onChange={(event) => onChange({ ...gpu, minVramGb: event.target.value })}
          />
        </Field>
        <Field label="Min CUDA" htmlFor={`${idPrefix}-cuda`}>
          <Input
            id={`${idPrefix}-cuda`}
            value={gpu.minCuda}
            disabled={disabled}
            placeholder="e.g. 12.0"
            aria-invalid={!parsed.cudaValid}
            onChange={(event) => onChange({ ...gpu, minCuda: event.target.value })}
            className="font-mono"
          />
        </Field>
      </FieldGrid>
      <SwitchField
        id={`${idPrefix}-whole-host`}
        checked={gpu.wholeHost}
        disabled={disabled || wholeHostDisabled}
        onCheckedChange={(wholeHost) => onChange({ ...gpu, wholeHost })}
        title="Whole host (all GPUs)"
        description={wholeHostDescription}
        className="py-0"
      />
    </>
  )
}

export function VideoEncodingFields({
  idPrefix,
  video,
  onChange,
  disabled,
}: {
  idPrefix: string
  video: VideoDraft
  onChange: (next: VideoDraft) => void
  disabled: boolean
}) {
  const fpsValid = parseVideoFps(video.fps) !== null
  const crfValid = parseVideoCrf(video.crf) !== null
  const fpsPreset = VIDEO_FPS_PRESETS.find((preset) => preset === video.fps.trim()) ?? null
  const crfPreset = VIDEO_CRF_PRESETS.find((preset) => preset.value === video.crf.trim())?.value ?? null

  return (
    <div className="flex flex-col">
      <SwitchField
        id={`${idPrefix}-encode-video`}
        checked={video.encode}
        disabled={disabled}
        onCheckedChange={(encode) => onChange({ ...video, encode })}
        title="Encode MP4 on completion"
        description="ffmpeg assembles output.mp4 (H.264, faststart) after the last frame. Frame files are kept."
      />
      {video.encode && (
        <FieldGrid className="rounded-lg bg-muted/40 p-3 ring-1 ring-border ring-inset">
          <Field
            label="Frame rate"
            htmlFor={`${idPrefix}-video-fps`}
            aside="1–240 fps"
            error={fpsValid ? null : "Whole number between 1 and 240."}
          >
            <div className="flex items-center gap-2">
              <Segmented
                value={fpsPreset}
                options={VIDEO_FPS_PRESETS.map((id) => ({ id, label: id }))}
                onChange={(fps) => onChange({ ...video, fps })}
                disabled={disabled}
                label="MP4 framerate presets"
                className="flex-nowrap"
              />
              <Input
                id={`${idPrefix}-video-fps`}
                type="number"
                min={1}
                max={240}
                step={1}
                value={video.fps}
                disabled={disabled}
                aria-invalid={!fpsValid}
                onChange={(event) => onChange({ ...video, fps: event.target.value })}
                className="h-7 w-20"
              />
            </div>
          </Field>
          <Field
            label="Quality (CRF)"
            htmlFor={`${idPrefix}-video-crf`}
            aside="0 lossless – 51"
            error={crfValid ? null : "Whole number between 0 and 51."}
          >
            <div className="flex flex-wrap items-center gap-2">
              <Segmented
                value={crfPreset}
                options={VIDEO_CRF_PRESETS.map((preset) => ({ id: preset.value, label: preset.label }))}
                onChange={(crf) => onChange({ ...video, crf })}
                disabled={disabled}
                label="MP4 CRF quality presets"
              />
              <Input
                id={`${idPrefix}-video-crf`}
                type="number"
                min={0}
                max={51}
                step={1}
                value={video.crf}
                disabled={disabled}
                aria-invalid={!crfValid}
                onChange={(event) => onChange({ ...video, crf: event.target.value })}
                className="h-7 w-16"
              />
            </div>
          </Field>
        </FieldGrid>
      )}
    </div>
  )
}

export function EnvEditor({
  rows,
  onChange,
  disabled,
  injected,
}: {
  rows: readonly EnvRow[]
  onChange: (next: EnvRow[]) => void
  disabled: boolean
  injected: readonly string[]
}) {
  const nextId = useRef(100)
  const update = (id: number, patch: Partial<EnvRow>) =>
    onChange(rows.map((row) => (row.id === id ? { ...row, ...patch } : row)))

  return (
    <div className="flex flex-col gap-2.5">
      {rows.length > 0 && (
        <div className="flex flex-col gap-1.5">
          {rows.map((row) => (
            <div key={row.id} className="flex items-center gap-1.5">
              <Input
                value={row.key}
                disabled={disabled}
                placeholder="KEY"
                aria-label="Environment variable key"
                aria-invalid={isEnvKeyInvalid(row.key)}
                onChange={(event) => update(row.id, { key: event.target.value })}
                className="h-8 w-2/5 font-mono text-xs"
              />
              <span aria-hidden className="text-xs text-muted-foreground">=</span>
              <Input
                value={row.value}
                disabled={disabled}
                placeholder="value"
                aria-label="Environment variable value"
                onChange={(event) => update(row.id, { value: event.target.value })}
                className="h-8 flex-1 font-mono text-xs"
              />
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                disabled={disabled}
                aria-label="Remove variable"
                onClick={() => onChange(rows.filter((r) => r.id !== row.id))}
              >
                <Trash2 />
              </Button>
            </div>
          ))}
        </div>
      )}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="min-w-0 text-[11px] text-muted-foreground">
          Always injected:{" "}
          {injected.map((name, index) => (
            <span key={name}>
              {index > 0 && ", "}
              <code className="font-mono text-foreground/75">{name}</code>
            </span>
          ))}
        </p>
        <Button
          type="button"
          variant="outline"
          size="xs"
          disabled={disabled}
          onClick={() => {
            nextId.current += 1
            onChange([...rows, { id: nextId.current, key: "", value: "" }])
          }}
        >
          <Plus data-icon="inline-start" />
          Add variable
        </Button>
      </div>
    </div>
  )
}
