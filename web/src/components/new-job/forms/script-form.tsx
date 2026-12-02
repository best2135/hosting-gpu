import { Terminal } from "lucide-react"
import { Disclosure } from "@/components/ui/collapsible"
import { Field, FieldGrid } from "@/components/ui/field"
import { Input, Textarea } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import { EnvEditor, GpuConstraintsFields } from "../fields"
import { gpuConstraintsSummary, parseWholeNumber, type DraftFormProps, type ScriptDraft } from "../model"
import { TASK_ENV } from "../presets"

export function ScriptForm({ draft, patch, disabled }: DraftFormProps<ScriptDraft>) {
  return (
    <SectionCard title="Script" icon={<Terminal />} bodyClassName="gap-5">
      <Field
        label={
          <>
            Shell script <code className="font-mono font-normal text-muted-foreground">sh -c</code>
          </>
        }
        htmlFor="command-script"
        aside={
          <>
            print <code className="font-mono">PROGRESS: 0..100</code> for live progress
          </>
        }
        hint={
          <>
            Each task gets <code className="font-mono">TASK_INDEX</code>, <code className="font-mono">TASK_COUNT</code>,
            and <code className="font-mono">OUT_DIR</code>. Files written to <code className="font-mono">$OUT_DIR</code> become
            job outputs.
          </>
        }
      >
        <Textarea
          id="command-script"
          value={draft.script}
          disabled={disabled}
          rows={9}
          onChange={(event) => patch({ script: event.target.value })}
          className="min-h-44"
        />
      </Field>
      <FieldGrid>
        <Field label="Parallel tasks" htmlFor="cmd-tasks" aside="1–1000">
          <Input
            id="cmd-tasks"
            type="number"
            min={1}
            max={1000}
            step={1}
            value={draft.tasks}
            disabled={disabled}
            aria-invalid={parseWholeNumber(draft.tasks, 1, 1000) === null}
            onChange={(event) => patch({ tasks: event.target.value })}
          />
        </Field>
      </FieldGrid>
      <div>
        <Disclosure title="GPU constraints" summary={gpuConstraintsSummary(draft.gpu) ?? "Any host, CPU ok"}>
          <GpuConstraintsFields
            idPrefix="cmd"
            gpu={draft.gpu}
            onChange={(gpu) => patch({ gpu })}
            disabled={disabled}
            wholeHostDescription="Wait until every GPU on a host is idle and expose all of them instead of pinning CUDA_VISIBLE_DEVICES to one."
          />
        </Disclosure>
        <Disclosure
          title="Environment variables"
          summary={draft.env.length > 0 ? `${draft.env.length} custom` : "None"}
          className="border-b"
        >
          <EnvEditor rows={draft.env} onChange={(env) => patch({ env })} disabled={disabled} injected={TASK_ENV} />
        </Disclosure>
      </div>
    </SectionCard>
  )
}
