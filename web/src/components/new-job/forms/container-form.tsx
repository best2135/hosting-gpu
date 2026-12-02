import { Box } from "lucide-react"
import { Disclosure } from "@/components/ui/collapsible"
import { Field, FieldGrid, SwitchField } from "@/components/ui/field"
import { Input, Textarea } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import { ArgvPreview, EnvEditor, GpuConstraintsFields } from "../fields"
import { gpuConstraintsSummary, parseWholeNumber, type ContainerDraft, type DraftFormProps } from "../model"
import { TASK_ENV } from "../presets"

export function ContainerForm({ draft, patch, disabled }: DraftFormProps<ContainerDraft>) {
  return (
    <SectionCard title="Container" icon={<Box />} bodyClassName="gap-5">
      <Field label="Docker image" htmlFor="container-image">
        <Input
          id="container-image"
          value={draft.image}
          disabled={disabled}
          placeholder="pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime"
          onChange={(event) => patch({ image: event.target.value })}
          className="font-mono text-xs"
        />
      </Field>
      <Field label="Command" htmlFor="container-cmd" aside="shell-quoted tokens" optional hint={<ArgvPreview raw={draft.command} />}>
        <Textarea
          id="container-cmd"
          value={draft.command}
          disabled={disabled}
          rows={3}
          placeholder="python3 train.py --epochs 10"
          onChange={(event) => patch({ command: event.target.value })}
        />
      </Field>
      <FieldGrid>
        <Field label="Parallel tasks" htmlFor="ctr-tasks" aside="1–1000">
          <Input
            id="ctr-tasks"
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
        <SwitchField
          id="ctr-use-gpu"
          checked={draft.useGpu}
          disabled={disabled}
          onCheckedChange={(useGpu) => patch({ useGpu, gpu: useGpu ? draft.gpu : { ...draft.gpu, wholeHost: false } })}
          title="Use NVIDIA GPU (--gpus)"
          description="Needs the Docker GPU runtime on the host. Turn off for CPU-only containers."
          className="border-t"
        />
        <Disclosure title="GPU constraints" summary={gpuConstraintsSummary(draft.gpu) ?? "Any GPU"}>
          <GpuConstraintsFields
            idPrefix="ctr"
            gpu={draft.gpu}
            onChange={(gpu) => patch({ gpu })}
            disabled={disabled}
            wholeHostDisabled={!draft.useGpu}
            wholeHostDescription="Reserve every GPU on the host (--gpus all) for multi-GPU training or inference."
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
