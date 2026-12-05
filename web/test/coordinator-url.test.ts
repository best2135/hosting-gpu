import assert from "node:assert/strict"
import { test } from "node:test"
import { agentSocketUrl, coordinatorHttpUrl, phoneCoordinatorHttpUrl, shareableHost } from "../src/lib/coordinator-url.ts"

const shortName = { protocol: "http:", host: "renderbox:7420", port: "7420" }
const info = { dns_name: "renderbox.tail1234.ts.net", tailscale_ipv4: "100.64.0.7" }

test("links use the full MagicDNS name and keep the browser's port and scheme", () => {
  assert.equal(coordinatorHttpUrl(info, shortName), "http://renderbox.tail1234.ts.net:7420")
  assert.equal(agentSocketUrl(info, shortName), "ws://renderbox.tail1234.ts.net:7420/api/agent")
  const https = { protocol: "https:", host: "renderbox.tail1234.ts.net", port: "" }
  assert.equal(coordinatorHttpUrl(info, https), "https://renderbox.tail1234.ts.net")
  assert.equal(agentSocketUrl(info, https), "wss://renderbox.tail1234.ts.net/api/agent")
})

test("phone links prefer Tailscale IPv4 on plain HTTP to avoid mobile HTTPS-First upgrades", () => {
  assert.equal(phoneCoordinatorHttpUrl(info, shortName), "http://100.64.0.7:7420")
  const https = { protocol: "https:", host: "renderbox.tail1234.ts.net", port: "" }
  assert.equal(phoneCoordinatorHttpUrl(info, https), "https://renderbox.tail1234.ts.net")
  assert.equal(phoneCoordinatorHttpUrl({ dns_name: "renderbox.tail1234.ts.net", tailscale_ipv4: null }, shortName), "http://renderbox.tail1234.ts.net:7420")
})

test("without a DNS name the Tailscale IP is used, and without either the browser's host", () => {
  assert.equal(shareableHost({ dns_name: null, tailscale_ipv4: "100.64.0.7" }, shortName), "100.64.0.7:7420")
  assert.equal(shareableHost({ dns_name: null, tailscale_ipv4: null }, shortName), "renderbox:7420")
  assert.equal(shareableHost(null, shortName), "renderbox:7420")
})
