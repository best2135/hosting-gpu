import assert from "node:assert/strict"
import { test } from "node:test"
import type { AgentBuild } from "../src/gen/AgentBuild.ts"
import { initialOs, installCommand, mcpInstallCommand, visitorOs } from "../src/lib/agent-install.ts"

const build = (os: AgentBuild["os"]): AgentBuild => ({
  target: `x86_64-${os}`,
  os,
  arch: "x86_64",
  size_bytes: 1,
  sha256: "00",
})

test("each OS gets the one-liner for its shell", () => {
  const url = "http://renderbox.tail1234.ts.net:7420"
  assert.equal(installCommand("linux", url), "curl -fsSL http://renderbox.tail1234.ts.net:7420/install.sh | sh")
  assert.equal(installCommand("macos", url), "curl -fsSL http://renderbox.tail1234.ts.net:7420/install.sh | sh")
  assert.equal(installCommand("windows", url), "irm http://renderbox.tail1234.ts.net:7420/install.ps1 | iex")
})

test("the MCP install has its own script per shell", () => {
  const url = "http://renderbox.tail1234.ts.net:7420"
  assert.equal(mcpInstallCommand("linux", url), "curl -fsSL http://renderbox.tail1234.ts.net:7420/install-mcp.sh | sh")
  assert.equal(mcpInstallCommand("macos", url), "curl -fsSL http://renderbox.tail1234.ts.net:7420/install-mcp.sh | sh")
  assert.equal(mcpInstallCommand("windows", url), "irm http://renderbox.tail1234.ts.net:7420/install-mcp.ps1 | iex")
})

test("the visitor's OS comes from client hints first, then the user agent, and phones have none", () => {
  const chromeOnMac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/131.0 Safari/537.36"
  assert.equal(visitorOs(chromeOnMac, "Windows"), "windows")
  assert.equal(visitorOs(chromeOnMac), "macos")
  assert.equal(visitorOs("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Gecko/20100101 Firefox/133.0"), "windows")
  assert.equal(visitorOs("Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0"), "linux")
  assert.equal(visitorOs("Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) Mobile/15E148"), null)
  assert.equal(visitorOs("Mozilla/5.0 (Linux; Android 15; Pixel 9) Mobile Safari/537.36"), null)
})

test("the visitor's tab opens when it has a build, otherwise the first that does", () => {
  const all = [build("linux"), build("macos"), build("windows")]
  assert.equal(initialOs(all, "windows"), "windows")
  assert.equal(initialOs([build("windows"), build("macos")], "linux"), "macos")
  assert.equal(initialOs([build("windows")], null), "windows")
  assert.equal(initialOs([], "linux"), null)
})
