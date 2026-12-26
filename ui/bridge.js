// Dual IPC / Rust Preview Bridge — zero TypeScript backend.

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
  async selectActiveModel(providerId, model) {
    if (isTauri()) return tauriInvoke("select_active_model_cmd", { providerId, model });
    return httpJson("/api/ai/select-model", "POST", {
      provider_id: providerId,
      model,
    });
  },
  async upsertAiProvider(input) {
    if (isTauri()) return tauriInvoke("upsert_ai_provider_cmd", { input });
    return httpJson("/api/ai/providers", "POST", input);
  },
  async deleteAiProvider(providerId) {
    if (isTauri()) return tauriInvoke("delete_ai_provider_cmd", { providerId });
    return httpJson("/api/ai/providers/delete", "POST", {
      provider_id: providerId,
    });
  },
  async probeAiProvider(req) {
    if (isTauri()) return tauriInvoke("probe_ai_provider_cmd", { req });
    return httpJson("/api/ai/providers/probe", "POST", req);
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
  async refreshMarket() {
    if (isTauri()) return tauriInvoke("refresh_market_sources_cmd");
    return httpJson("/api/refresh-market", "POST", {});
  },
  async updateCharacter(budgetExalted, resChaos) {
    if (isTauri()) {
      return tauriInvoke("set_character_profile_cmd", {
        budgetExalted,
        resChaos,
      });
    }
    return httpJson("/api/character", "POST", {
      budget_exalted: budgetExalted,
      res_chaos: resChaos,
    });
  },
  async toggleWindow(label, visible) {
    if (isTauri()) return tauriInvoke("toggle_window", { label, visible });
    return { label, visible, preview: true };
  },
};
