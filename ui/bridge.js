// Dual IPC / Rust Preview Bridge — zero TypeScript backend.
// Inside Tauri v2 desktop, invokes native Rust #[tauri::command] handlers.
// Inside headless Chromium / browser preview, talks to the Rust preview-server on the same origin.

export const isTauri = () =>
  typeof window !== "undefined" && Boolean(window.__TAURI__?.core?.invoke);

async function tauriInvoke(cmd, args = {}) {
  return window.__TAURI__.core.invoke(cmd, args);
}

async function httpJson(path, method = "GET", body = null) {
  const opts = { method, headers: { "Content-Type": "application/json" } };
  if (body !== null) opts.body = JSON.stringify(body);
  const res = await fetch(path, opts);
  const data = await res.json();
  if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
  return data;
}

export const atlasBridge = {
  async getSnapshot() {
    if (isTauri()) return tauriInvoke("get_workspace_snapshot");
    return httpJson("/api/snapshot");
  },
  async getTimeMachine(itemId) {
    if (isTauri()) return tauriInvoke("get_time_machine_cmd", { itemId });
    return httpJson(`/api/time-machine?item=${encodeURIComponent(itemId)}`);
  },
  async setLlmMode(mode) {
    if (isTauri()) return tauriInvoke("set_llm_mode", { mode });
    return httpJson("/api/llm-mode", "POST", { mode });
  },
  async runMission(prompt, simulateFlawFirst = false) {
    if (isTauri()) {
      return tauriInvoke("run_guild_mission_cmd", {
        prompt,
        simulateFlawFirst,
      });
    }
    return httpJson("/api/mission", "POST", {
      prompt,
      simulate_flaw_first: simulateFlawFirst,
    });
  },
  async applyFilter() {
    if (isTauri()) return tauriInvoke("apply_filter_with_bak");
    return httpJson("/api/filter/apply", "POST", {});
  },
  async rollbackFilter() {
    if (isTauri()) return tauriInvoke("rollback_filter_from_bak");
    return httpJson("/api/filter/rollback", "POST", {});
  },
  async getLibraryFacts() {
    if (isTauri()) return tauriInvoke("get_library_facts");
    return httpJson("/api/library");
  },
  async toggleWindow(label, visible) {
    if (isTauri()) return tauriInvoke("toggle_window", { label, visible });
    return { label, visible, preview: true };
  },
};
