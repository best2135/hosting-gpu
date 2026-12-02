/** Where this dashboard's coordinator answers, as seen from the browser. Vite's dev proxy forwards both. */
export function agentSocketUrl(): string {
  return `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/agent`
}

export function coordinatorHttpUrl(): string {
  return `${location.protocol}//${location.host}`
}

export const REPO_URL = "https://github.com/best2135/hosting-gpu.git"
