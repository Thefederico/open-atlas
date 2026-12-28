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
  async detectPaths() {
    if (isTauri()) return tauriInvoke("detect_poe2_paths_cmd");
    return httpJson("/api/setup/detect");
  },
  async saveSetupConfig(req) {
    if (isTauri()) return tauriInvoke("save_setup_config_cmd", { req });
    return httpJson("/api/setup", "POST", req);
  },
  async updateCharacterFull(input) {
    if (isTauri()) return tauriInvoke("update_character_full_cmd", { input });
    return httpJson("/api/character/full", "POST", input);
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
  async parsePob2Preview(raw) {
    if (isTauri()) return tauriInvoke("parse_pob2_character_cmd", { raw });
    return httpJson("/api/character/parse-pob2", "POST", { raw });
  },
  async importPob2(raw) {
    if (isTauri()) return tauriInvoke("import_pob2_character_cmd", { raw });
    return httpJson("/api/character/import-pob2", "POST", { raw });
  },
  async importClipboard(raw) {
    if (isTauri()) return tauriInvoke("import_clipboard_character_cmd", { raw });
    return httpJson("/api/character/import-clipboard", "POST", { raw });
  },
  async syncClientLogCharacter() {
    if (isTauri()) return tauriInvoke("sync_client_log_character_cmd");
    return httpJson("/api/character/sync-client-log", "POST", {});
  },
  async getAuthStatus() {
    if (isTauri()) return tauriInvoke("get_auth_status_cmd");
    return httpJson("/api/auth/status");
  },
  async startClerkLogin(useLoopbackFallback = false) {
    if (isTauri()) return tauriInvoke("start_clerk_login_cmd", { useLoopbackFallback });
    return httpJson("/api/auth/clerk/start", "POST", {
      use_loopback_fallback: useLoopbackFallback,
    });
  },
  async completeClerkCallback(code, stateParam) {
    if (isTauri()) return tauriInvoke("complete_clerk_callback_cmd", { code, stateParam });
    return httpJson("/api/auth/clerk/callback", "POST", { code, state: stateParam });
  },
  async logoutClerk() {
    if (isTauri()) return tauriInvoke("logout_clerk_cmd");
    return httpJson("/api/auth/clerk/logout", "POST", {});
  },
  async setBillingMode(mode) {
    if (isTauri()) return tauriInvoke("set_billing_mode_cmd", { mode });
    return httpJson("/api/auth/billing-mode", "POST", { mode });
  },
  async setGggOAuthFlag(enabled) {
    if (isTauri()) return tauriInvoke("set_ggg_oauth_flag_cmd", { enabled });
    return httpJson("/api/auth/ggg/flag", "POST", { enabled });
  },
  async updateGggOAuthConfig(clientId, contactEmail, scopes) {
    if (isTauri()) {
      return tauriInvoke("update_ggg_oauth_config_cmd", { clientId, contactEmail, scopes });
    }
    return httpJson("/api/auth/ggg/config", "POST", {
      client_id: clientId,
      contact_email: contactEmail,
      scopes,
    });
  },
  async startGggOAuthLogin() {
    if (isTauri()) return tauriInvoke("start_ggg_oauth_login_cmd");
    return httpJson("/api/auth/ggg/start", "POST", {});
  },
  async logoutGggOAuth() {
    if (isTauri()) return tauriInvoke("logout_ggg_oauth_cmd");
    return httpJson("/api/auth/ggg/logout", "POST", {});
  },
  async setModeBStrictHotkey(enabled) {
    if (isTauri()) return tauriInvoke("set_mode_b_strict_hotkey_cmd", { enabled });
    return httpJson("/api/overlay/mode-b-strict", "POST", { enabled });
  },
  async triggerModeBCapture(manualHotkeyTriggered) {
    if (isTauri()) return tauriInvoke("trigger_mode_b_capture_cmd", { manualHotkeyTriggered });
    return httpJson("/api/overlay/mode-b-capture", "POST", {
      manual_hotkey_triggered: manualHotkeyTriggered,
    });
  },
  async toggleWindow(label, visible) {
    if (isTauri()) return tauriInvoke("toggle_window", { label, visible });
    return { label, visible, preview: true };
  },
  async startMissionStream(prompt, simulateFlawFirst = false) {
    if (isTauri()) {
      const session_id = await tauriInvoke("start_mission_stream_cmd", {
        prompt,
        simulateFlawFirst,
      });
      return { session_id, status: "started" };
    }
    return httpJson("/api/sessions", "POST", {
      prompt,
      simulate_flaw_first: simulateFlawFirst,
    });
  },
  async cancelMission(sessionId) {
    if (isTauri()) return tauriInvoke("cancel_mission_cmd", { sessionId });
    return httpJson(`/api/sessions/${encodeURIComponent(sessionId)}/cancel`, "POST", {});
  },
  async decideApproval(approvalId, decision, modifiedContent = null) {
    if (isTauri()) {
      return tauriInvoke("decide_approval_cmd", {
        approvalId,
        decision,
        modifiedContent,
      });
    }
    return httpJson(`/api/approvals/${encodeURIComponent(approvalId)}/decide`, "POST", {
      decision,
      modified_content: modifiedContent,
    });
  },
  async getSessionEvents(sessionId, afterSeq = 0) {
    if (isTauri()) {
      return tauriInvoke("get_session_events_cmd", { sessionId, afterSeq });
    }
    return httpJson(
      `/api/sessions/${encodeURIComponent(sessionId)}/events?after_seq=${encodeURIComponent(afterSeq)}`
    );
  },
  async getCloseGuardStatus() {
    if (isTauri()) return tauriInvoke("get_close_guard_status_cmd");
    return httpJson("/api/guard/close-status");
  },
  async confirmForceClose() {
    if (isTauri()) return tauriInvoke("confirm_force_close_cmd");
    return { ok: true };
  },
  subscribeSessionEvents(sessionId, onEvent, onError = null) {
    if (isTauri() && window.__TAURI__?.event?.listen) {
      let unlisten = null;
      let closed = false;
      window.__TAURI__.event
        .listen("atlas:session-event", (msg) => {
          const env = msg?.payload;
          if (!closed && env && (!sessionId || env.session_id === sessionId)) {
            onEvent(env);
          }
        })
        .then((fn) => {
          unlisten = fn;
          if (closed && typeof fn === "function") fn();
        })
        .catch((err) => {
          if (typeof onError === "function") onError(err);
        });
      return () => {
        closed = true;
        if (typeof unlisten === "function") unlisten();
      };
    }

    const url = `/api/sessions/${encodeURIComponent(sessionId)}/stream`;
    const es = new EventSource(url);
    const EVENT_TYPES = [
      "mission_started",
      "step_recorded",
      "specialist_delegated",
      "token_delta",
      "guardian_veto",
      "approval_requested",
      "approval_decided",
      "deliverables_ready",
      "mission_completed",
      "mission_failed",
    ];
    for (const evType of EVENT_TYPES) {
      es.addEventListener(evType, (e) => {
        try {
          onEvent(JSON.parse(e.data));
        } catch {
          // ignore malformed keepalive payload
        }
      });
    }
    es.onmessage = (e) => {
      try {
        onEvent(JSON.parse(e.data));
      } catch {
        // ignore keepalive
      }
    };
    es.onerror = (err) => {
      if (typeof onError === "function") onError(err);
    };
    return () => es.close();
  },
  onCloseGuardPrompt(callback) {
    if (isTauri() && window.__TAURI__?.event?.listen) {
      window.__TAURI__.event
        .listen("atlas:close-guard-prompt", (msg) => {
          if (typeof callback === "function") callback(msg?.payload || {});
        })
        .catch(() => {});
    }
  },
};
