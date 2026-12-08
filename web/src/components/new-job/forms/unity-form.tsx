import { Layers } from "lucide-react"
import { Disclosure } from "@/components/ui/collapsible"
import { Field, FieldGrid, SwitchField } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import { ParallelTaskFields } from "../fields"
import { MAX_UNITY_TASKS, type DraftFormProps, type UnityDraft } from "../model"

export function UnityForm({ draft, patch, disabled }: DraftFormProps<UnityDraft>) {
  const advanced = [
    draft.version.trim() && `Unity ${draft.version.trim()}`,
    draft.extraArgs.trim() && "extra args",
    draft.noGraphics && "-nographics",
  ].filter(Boolean)
  return (
    <SectionCard title="Batchmode build" icon={<Layers />} bodyClassName="gap-5">
      <FieldGrid>
        <Field label="-executeMethod" htmlFor="unity-method" className="sm:col-span-2">
          <Input
            id="unity-method"
            value={draft.executeMethod}
            disabled={disabled}
            placeholder="BuildScript.PerformBuild"
            onChange={(event) => patch({ executeMethod: event.target.value })}
            className="font-mono text-xs"
          />
        </Field>
        <Field label="Project directory" htmlFor="unity-dir">
          <Input
            id="unity-dir"
            value={draft.projectDir}
            disabled={disabled}
            placeholder="."
            onChange={(event) => patch({ projectDir: event.target.value })}
            className="font-mono text-xs"
          />
        </Field>
        <Field label="Build target" htmlFor="unity-target" optional>
          <Input
            id="unity-target"
            value={draft.buildTarget}
            disabled={disabled}
            placeholder="StandaloneLinux64"
            onChange={(event) => patch({ buildTarget: event.target.value })}
          />
        </Field>
      </FieldGrid>
      <div className="flex flex-col gap-2">
        <ParallelTaskFields
          idPrefix="unity"
          tasks={draft.tasks}
          perGpu={draft.perGpu}
          maxTasks={MAX_UNITY_TASKS}
          disabled={disabled}
          onChange={patch}
        />
        <p className="text-xs text-muted-foreground">
          Each task runs the same method with <code className="font-mono">TASK_INDEX</code> and{" "}
          <code className="font-mono">TASK_COUNT</code> set, so your script can take its share of scenes or frames.
        </p>
      </div>
      <Disclosure title="Advanced" summary={advanced.length > 0 ? advanced.join(" · ") : "GPU on, any Unity version"} className="border-b">
        <FieldGrid>
          <Field label="Unity version prefix" htmlFor="unity-version" optional>
            <Input
              id="unity-version"
              value={draft.version}
              disabled={disabled}
              placeholder="e.g. 6000.0"
              onChange={(event) => patch({ version: event.target.value })}
              className="font-mono"
            />
          </Field>
          <Field label="Extra CLI args" htmlFor="unity-args" optional>
            <Input
              id="unity-args"
              value={draft.extraArgs}
              disabled={disabled}
              placeholder="-buildVersion 1.2.0"
              onChange={(event) => patch({ extraArgs: event.target.value })}
              className="font-mono text-xs"
            />
          </Field>
        </FieldGrid>
        <SwitchField
          id="unity-no-graphics"
          checked={draft.noGraphics}
          disabled={disabled}
          onCheckedChange={(noGraphics) => patch({ noGraphics })}
          title="Disable GPU (-nographics)"
          description="Skips GPU initialization, so the job can also run on hosts without a GPU. Leave off so Unity Recorder and GPU lightmap baking use the worker GPU."
          className="py-0"
        />
      </Disclosure>
    </SectionCard>
  )
}
