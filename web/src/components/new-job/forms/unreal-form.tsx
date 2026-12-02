import { Film } from "lucide-react"
import { Disclosure } from "@/components/ui/collapsible"
import { Field, FieldGrid } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import { parseFrames } from "@/lib/frames"
import { VideoEncodingFields } from "../fields"
import { parseWholeNumber, type DraftFormProps, type UnrealDraft } from "../model"

export function UnrealForm({ draft, patch, disabled, taskCount }: DraftFormProps<UnrealDraft> & { taskCount: number | null }) {
  const frames = parseFrames(draft.frames)
  const text = (id: string, key: "projectFile" | "map" | "sequence" | "config", placeholder: string) => (
    <Input
      id={id}
      value={draft[key]}
      disabled={disabled}
      placeholder={placeholder}
      onChange={(event) => patch({ [key]: event.target.value })}
      className="font-mono text-xs"
    />
  )
  return (
    <SectionCard title="Movie Render Queue" icon={<Film />} bodyClassName="gap-5">
      <FieldGrid>
        <Field label=".uproject path" htmlFor="ue-project" className="sm:col-span-2">
          {text("ue-project", "projectFile", "MyProject/MyProject.uproject or /projects/MyProject/MyProject.uproject")}
        </Field>
        <Field label="Map" htmlFor="ue-map">
          {text("ue-map", "map", "/Game/Maps/MainLevel")}
        </Field>
        <Field label="Level Sequence" htmlFor="ue-sequence">
          {text("ue-sequence", "sequence", "/Game/Cinematics/Shot01")}
        </Field>
        <Field label="MoviePipelineConfig" htmlFor="ue-config" className="sm:col-span-2">
          {text("ue-config", "config", "/Game/Cinematics/MRQ_HighQuality")}
        </Field>
        <Field
          label="Frames"
          htmlFor="ue-frames"
          error={frames.ok ? null : frames.error}
          hint={frames.ok && `${frames.count} frames${taskCount !== null ? ` · ${taskCount} tasks` : ""}`}
        >
          <Input
            id="ue-frames"
            value={draft.frames}
            disabled={disabled}
            placeholder="1-120"
            aria-invalid={!frames.ok}
            onChange={(event) => patch({ frames: event.target.value })}
            className="font-mono"
          />
        </Field>
        <Field label="Chunk size" htmlFor="ue-chunk" aside="frames per task">
          <Input
            id="ue-chunk"
            type="number"
            min={1}
            step={1}
            value={draft.chunk}
            disabled={disabled}
            aria-invalid={parseWholeNumber(draft.chunk, 1) === null}
            onChange={(event) => patch({ chunk: event.target.value })}
          />
        </Field>
      </FieldGrid>
      <div>
        <Disclosure title="Engine version" summary={draft.version.trim() ? `UE ${draft.version.trim()}` : "Any installed UE5"}>
          <Field label="Version prefix" htmlFor="ue-version" optional hint="Only hosts with a matching Unreal install are eligible.">
            <Input
              id="ue-version"
              value={draft.version}
              disabled={disabled}
              placeholder="e.g. 5.5"
              onChange={(event) => patch({ version: event.target.value })}
              className="font-mono sm:max-w-48"
            />
          </Field>
        </Disclosure>
        <div className="border-t border-border">
          <VideoEncodingFields idPrefix="ue" video={draft.video} onChange={(video) => patch({ video })} disabled={disabled} />
        </div>
      </div>
    </SectionCard>
  )
}
