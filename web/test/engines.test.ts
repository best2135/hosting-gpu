import assert from "node:assert/strict"
import { test } from "node:test"
import { cleanEnginePath, enginePathPlaceholder, hostPlatform } from "../src/lib/engines.ts"

test("hostPlatform reads the agent's OS string", () => {
  assert.equal(hostPlatform("Windows 11 Pro 24H2"), "windows")
  assert.equal(hostPlatform("macOS Sequoia 15.4"), "macos")
  assert.equal(hostPlatform("Ubuntu 24.04.2 LTS"), "linux")
  assert.equal(hostPlatform(""), "linux")
})

test("placeholders follow the host's OS", () => {
  assert.match(enginePathPlaceholder("blender", "windows"), /^C:\\Program Files\\.*blender\.exe$/)
  assert.equal(enginePathPlaceholder("unity", "linux"), "/opt/Unity/6000.2.5f1")
})

test("cleanEnginePath strips Explorer's quotes and surrounding space", () => {
  assert.equal(cleanEnginePath(String.raw`  "C:\Blender 4.5\blender.exe" `), String.raw`C:\Blender 4.5\blender.exe`)
  assert.equal(cleanEnginePath("'/opt/blender'"), "/opt/blender")
  assert.equal(cleanEnginePath(`"/opt/it's here"`), "/opt/it's here")
  assert.equal(cleanEnginePath(`"unbalanced`), `"unbalanced`)
})
