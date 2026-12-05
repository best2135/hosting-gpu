import { Globe } from "lucide-react"
import { Disclosure } from "@/components/ui/collapsible"
import { Field, FieldGrid, SwitchField } from "@/components/ui/field"
import { Input, Textarea } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import { SESSION_RUNTIME_META, swarmable } from "@/lib/workloads"
import { ArgvPreview, EnvEditor, GpuConstraintsFields, Segmented } from "../fields"
import {
  gpuConstraintsSummary,
  MAX_SESSION_REPLICAS,
  parseWholeNumber,
  sessionReplicas,
  type DraftFormProps,
  type SessionDraft,
} from "../model"
import { SESSION_RUNTIMES } from "../presets"

const SESSION_ENV = ["SESSION_PORT", "SESSION_BASE_PATH", "SESSION_TOKEN", "HF_HOME"] as const

export function SessionForm({ draft, patch, disabled }: DraftFormProps<SessionDraft>) {
  const commandArgs = draft.command.trim()
  return (
    <SectionCard title="Session" icon={<Globe />} bodyClassName="gap-5">
      <Field label="Runtime" hint="Controls how the coordinator proxies the web UI.">
        <Segmented
          value={draft.runtime}
          options={SESSION_RUNTIMES}
          onChange={(runtime) => patch({ runtime, port: String(SESSION_RUNTIME_META[runtime].defaultPort) })}
          disabled={disabled}
          label="Session runtime"
        />
      </Field>
      <FieldGrid className="sm:grid-cols-[1fr_9rem]">
        <Field label="Docker image" htmlFor="session-image">
          <Input
            id="session-image"
            value={draft.image}
            disabled={disabled}
            placeholder="quay.io/jupyter/pytorch-notebook:cuda12-latest"
            onChange={(event) => patch({ image: event.target.value })}
            className="font-mono text-xs"
          />
        </Field>
        <Field label="Port" htmlFor="session-port" aside="1–65535">
          <Input
            id="session-port"
            type="number"
            min={1}
            max={65535}
            step={1}
            value={draft.port}
            disabled={disabled}
            aria-invalid={parseWholeNumber(draft.port, 1, 65535) === null}
            onChange={(event) => patch({ port: event.target.value })}
          />
        </Field>
      </FieldGrid>
      {swarmable(draft.runtime) && (
        <Field
          label="Replicas"
          htmlFor="session-replicas"
          aside={`1–${MAX_SESSION_REPLICAS}`}
          hint="Identical containers across the farm's GPUs. Above 1, one swarm URL sends each request to the least busy replica."
        >
          <Input
            id="session-replicas"
            type="number"
            min={1}
            max={MAX_SESSION_REPLICAS}
            step={1}
            value={draft.replicas}
            disabled={disabled}
            aria-invalid={sessionReplicas(draft) === null}
            onChange={(event) => patch({ replicas: event.target.value })}
            className="w-36"
          />
        </Field>
      )}
      <div>
        <SwitchField
          id="session-persist-workspace"
          checked={draft.persistWorkspace}
          disabled={disabled}
          onCheckedChange={(persistWorkspace) => patch({ persistWorkspace })}
          title="Persistent /workspace"
          description="Mount your per-user volume so notebooks and models survive restarts and soft reclaims."
          className="border-t"
        />
        <SwitchField
          id="session-use-gpu"
          checked={draft.useGpu}
          disabled={disabled}
          onCheckedChange={(useGpu) => patch({ useGpu, gpu: useGpu ? draft.gpu : { ...draft.gpu, wholeHost: false } })}
          title="Use NVIDIA GPU (--gpus)"
          description="Needs the Docker GPU runtime. Turn off for CPU-only web tools."
          className="border-t"
        />
        <Disclosure
          title="Startup command"
          summary={commandArgs ? <ArgvPreview raw={draft.command} /> : "Runtime default"}
        >
          <Field label="Command tokens" htmlFor="session-cmd" optional>
            <Textarea
              id="session-cmd"
              value={draft.command}
              disabled={disabled}
              rows={2}
              placeholder={
                draft.runtime === "jupyter"
                  ? "Default: jupyter lab --ip=0.0.0.0 --port=8888 --ServerApp.base_url=..."
                  : "Leave blank to use image ENTRYPOINT/CMD"
              }
              onChange={(event) => patch({ command: event.target.value })}
              className="min-h-16"
            />
          </Field>
        </Disclosure>
        <Disclosure title="GPU constraints" summary={gpuConstraintsSummary(draft.gpu) ?? "Any GPU"}>
          <GpuConstraintsFields
            idPrefix="session"
            gpu={draft.gpu}
            onChange={(gpu) => patch({ gpu })}
            disabled={disabled}
            wholeHostDisabled={!draft.useGpu}
            wholeHostDescription="Reserve every GPU on the host for large models or multi-GPU notebooks."
          />
        </Disclosure>
        <Disclosure
          title="Environment variables"
          summary={draft.env.length > 0 ? `${draft.env.length} custom` : "None"}
          className="border-b"
        >
          <EnvEditor rows={draft.env} onChange={(env) => patch({ env })} disabled={disabled} injected={SESSION_ENV} />
        </Disclosure>
      </div>
    </SectionCard>
  )
}
