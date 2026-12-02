import { Network } from "lucide-react"
import { Disclosure } from "@/components/ui/collapsible"
import { Field, FieldGrid, SwitchField } from "@/components/ui/field"
import { Input, Textarea } from "@/components/ui/input"
import { SectionCard } from "@/components/ui/section-card"
import { ArgvPreview, EnvEditor, GpuConstraintsFields } from "../fields"
import { gpuConstraintsSummary, parseWholeNumber, type DistributedDraft, type DraftFormProps } from "../model"

const GANG_ENV = ["MASTER_ADDR", "MASTER_PORT", "WORLD_SIZE", "NODE_RANK", "RANK", "LOCAL_WORLD_SIZE", "NCCL_SOCKET_IFNAME"] as const

export function DistributedForm({
  draft,
  patch,
  disabled,
  readyHosts,
}: DraftFormProps<DistributedDraft> & { readyHosts: number }) {
  const nodes = parseWholeNumber(draft.nodes, 1, 64)
  const short = nodes !== null && readyHosts < nodes
  return (
    <SectionCard title="Gang cluster" icon={<Network />} bodyClassName="gap-5">
      <FieldGrid>
        <Field
          label="Nodes"
          htmlFor="dist-nodes"
          aside={
            <span className={short ? "text-status-paused-fg" : "text-status-idle-fg"}>
              {readyHosts} {readyHosts === 1 ? "host" : "hosts"} ready
            </span>
          }
          hint={`WORLD_SIZE. All-or-nothing: reserves ${nodes ?? "N"} distinct hosts at once.`}
        >
          <Input
            id="dist-nodes"
            type="number"
            min={1}
            max={64}
            step={1}
            value={draft.nodes}
            disabled={disabled}
            aria-invalid={nodes === null}
            onChange={(event) => patch({ nodes: event.target.value })}
          />
        </Field>
        <Field
          label="Master port"
          htmlFor="dist-master-port"
          aside="MASTER_PORT"
          hint={
            <>
              Rank 0&apos;s Tailscale IP becomes <code className="font-mono">MASTER_ADDR</code>.
            </>
          }
        >
          <Input
            id="dist-master-port"
            type="number"
            min={1}
            max={65535}
            step={1}
            value={draft.masterPort}
            disabled={disabled}
            aria-invalid={parseWholeNumber(draft.masterPort, 1, 65535) === null}
            onChange={(event) => patch({ masterPort: event.target.value })}
          />
        </Field>
      </FieldGrid>
      <Field label="Docker image" htmlFor="dist-image">
        <Input
          id="dist-image"
          value={draft.image}
          disabled={disabled}
          placeholder="pytorch/pytorch:2.5.1-cuda12.4-cudnn9-runtime"
          onChange={(event) => patch({ image: event.target.value })}
          className="font-mono text-xs"
        />
      </Field>
      <Field label="Command" htmlFor="dist-cmd" aside="shell-quoted tokens" hint={<ArgvPreview raw={draft.command} />}>
        <Textarea
          id="dist-cmd"
          value={draft.command}
          disabled={disabled}
          rows={3}
          placeholder='sh -c "torchrun --nnodes=$WORLD_SIZE --node_rank=$NODE_RANK ..."'
          onChange={(event) => patch({ command: event.target.value })}
        />
      </Field>
      <div>
        <SwitchField
          id="dist-use-gpu"
          checked={draft.useGpu}
          disabled={disabled}
          onCheckedChange={(useGpu) => patch({ useGpu, gpu: useGpu ? draft.gpu : { ...draft.gpu, wholeHost: false } })}
          title="Use NVIDIA GPU (--gpus)"
          description="Needs the Docker GPU runtime on every participating node."
          className="border-t"
        />
        <Disclosure title="GPU constraints" summary={gpuConstraintsSummary(draft.gpu) ?? "Any GPU"}>
          <GpuConstraintsFields
            idPrefix="dist"
            gpu={draft.gpu}
            onChange={(gpu) => patch({ gpu })}
            disabled={disabled}
            wholeHostDisabled={!draft.useGpu}
            wholeHostDescription="Reserve all GPUs on each node (--gpus all). Recommended for multi-node DDP / NCCL."
          />
        </Disclosure>
        <Disclosure
          title="Environment variables"
          summary={draft.env.length > 0 ? `${draft.env.length} custom` : "None"}
          className="border-b"
        >
          <EnvEditor rows={draft.env} onChange={(env) => patch({ env })} disabled={disabled} injected={GANG_ENV} />
        </Disclosure>
      </div>
    </SectionCard>
  )
}
