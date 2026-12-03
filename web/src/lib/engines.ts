import type { Engine } from "../gen/Engine.ts"
import type { EngineSource } from "../gen/EngineSource.ts"

export const ENGINES: readonly Engine[] = ["blender", "unreal", "unity"]

export const ENGINE_LABEL: Record<Engine, string> = { blender: "Blender", unreal: "Unreal Engine", unity: "Unity" }

export const SOURCE_LABEL: Record<EngineSource, string> = { detected: "auto", flag: "flag", custom: "added" }

export const SOURCE_TITLE: Record<EngineSource, string> = {
  detected: "Found in a standard install location",
  flag: "Set with the agent's --engine flag",
  custom: "Added from the dashboard",
}

export type Platform = "windows" | "macos" | "linux"

/** The family of a host's `spec.os`, such as "Windows 11 Pro 24H2". */
export function hostPlatform(os: string): Platform {
  const lower = os.toLowerCase()
  if (lower.includes("windows")) return "windows"
  if (lower.includes("macos") || lower.includes("darwin")) return "macos"
  return "linux"
}

const PLACEHOLDERS: Record<Platform, Record<Engine, string>> = {
  windows: {
    blender: String.raw`C:\Program Files\Blender Foundation\Blender 4.5\blender.exe`,
    unreal: String.raw`D:\Epic Games\UE_5.6`,
    unity: String.raw`D:\Unity\6000.2.5f1\Editor\Unity.exe`,
  },
  macos: {
    blender: "/Applications/Blender.app",
    unreal: "/Users/Shared/Epic Games/UE_5.6",
    unity: "/Applications/Unity/Hub/Editor/6000.2.5f1",
  },
  linux: {
    blender: "/opt/blender-4.5/blender",
    unreal: "/opt/UnrealEngine",
    unity: "/opt/Unity/6000.2.5f1",
  },
}

export function enginePathPlaceholder(engine: Engine, platform: Platform): string {
  return PLACEHOLDERS[platform][engine]
}

/** `raw` without surrounding whitespace or the quotes Explorer's "Copy as path" adds. */
export function cleanEnginePath(raw: string): string {
  return raw.trim().replace(/^(["'])(.*)\1$/s, "$2").trim()
}

/** Matches a requested version or a prefix ending at a version component. */
export function engineVersionMatches(installed: string, requested: string): boolean {
  if (!requested) return true
  if (!installed.startsWith(requested)) return false
  const rest = installed.slice(requested.length)
  return !rest || /^[.-]/.test(rest) || (/\d$/.test(requested) && /^[abfp]\d/.test(rest))
}
