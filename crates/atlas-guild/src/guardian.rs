use std::sync::{Arc, Mutex};

use atlas_core::knowledge::LA_FRAGUA_TOOLS;
use atlas_core::security::assert_no_poesessid;

use crate::specialists::SPECIALIST_TOOL_NAMES;

pub const MAX_GUARDIAN_RETRIES: u8 = 3;

/// Stateful monotonic deny-only audit state shared with `El Guardián` hooks.
#[derive(Debug, Default)]
pub struct GuardianHookState {
    pub vetos: Mutex<Vec<GuardianVetoEvent>>,
    pub attempts: Mutex<u32>,
    pub escalated: Mutex<bool>,
    pub cancelled_tool_calls: Mutex<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct GuardianVetoEvent {
    pub attempt: u8,
    pub reasons: Vec<String>,
}

impl GuardianHookState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_veto(&self, attempt: u8, reasons: Vec<String>) {
        if let Ok(mut list) = self.vetos.lock() {
            list.push(GuardianVetoEvent { attempt, reasons });
        }
        if let Ok(mut a) = self.attempts.lock() {
            *a = (*a).max(attempt as u32);
        }
    }

    pub fn mark_escalated(&self) {
        if let Ok(mut e) = self.escalated.lock() {
            *e = true;
        }
    }

    pub fn record_tool_cancel(&self, reason: String) {
        if let Ok(mut list) = self.cancelled_tool_calls.lock() {
            list.push(reason);
        }
    }

    pub fn is_escalated(&self) -> bool {
        self.escalated.lock().map(|g| *g).unwrap_or(false)
    }

    pub fn veto_count(&self) -> usize {
        self.vetos.lock().map(|g| g.len()).unwrap_or(0)
    }

    pub fn snapshot_vetos(&self) -> Vec<GuardianVetoEvent> {
        self.vetos.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn snapshot_tool_cancels(&self) -> Vec<String> {
        self.cancelled_tool_calls
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

/// Checks whether a tool name is authorized by La Fragua or the 7 PoE 2 specialists.
pub fn is_authorized_tool_name(name: &str) -> bool {
    LA_FRAGUA_TOOLS.contains(&name) || SPECIALIST_TOOL_NAMES.contains(&name)
}

/// Deny-only check for tool calls (used inside `BeforeToolCallEvent` hook and unit tests).
pub fn check_tool_call_policy(tool_name: &str, input_json: &str) -> Result<(), String> {
    if !is_authorized_tool_name(tool_name) {
        return Err(format!(
            "El Guardián bloqueó la herramienta no autorizada `{tool_name}`."
        ));
    }
    assert_no_poesessid(input_json, "tool input")?;
    let lower = input_json.to_ascii_lowercase();
    for forbidden in ["rm -rf", "sh -c", "powershell", "cmd.exe", "curl ", "wget "] {
        if lower.contains(forbidden) {
            return Err(format!(
                "El Guardián bloqueó directiva peligrosa `{forbidden}` en llamada a `{tool_name}`."
            ));
        }
    }
    Ok(())
}

/// Evaluates whether a retry is allowed under the hard `MAX_GUARDIAN_RETRIES` (3) cap.
/// Returns `true` to retry, `false` to escalate monotonically.
pub fn should_retry_after_veto(state: &Arc<GuardianHookState>, attempt_count: u32, reasons: Vec<String>) -> bool {
    let attempt_u8 = attempt_count.min(u8::MAX as u32) as u8;
    state.record_veto(attempt_u8, reasons);
    if attempt_count < MAX_GUARDIAN_RETRIES as u32 {
        true
    } else {
        state.mark_escalated();
        false
    }
}
