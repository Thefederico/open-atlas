use std::path::PathBuf;
use atlas_core::models::GuildRunState;
use atlas_core::MissionProjection;

fn load_fixture(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("tests")
        .join("snapshots")
        .join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("missing fixture {}: {e}", path.display()))
}

#[test]
fn replay_null_veto_retry_snapshot() {
    let events = MissionProjection::parse_jsonl(&load_fixture("session.v1.null-veto-retry.jsonl")).unwrap();
    let proj = MissionProjection::from_events(&events);
    assert_eq!(proj.state, GuildRunState::Approved);
    assert_eq!(proj.retries, 1);
    assert_eq!(proj.guardian_vetos.len(), 1);
    assert_eq!(proj.handoffs.len(), 1);
    assert_eq!(proj.handoffs[0].to, "mercado_tiempo_real");
    assert_eq!(proj.last_seq, 5);
}

#[test]
fn replay_poesessid_block_snapshot() {
    let events = MissionProjection::parse_jsonl(&load_fixture("session.v1.poesessid-block.jsonl")).unwrap();
    let proj = MissionProjection::from_events(&events);
    assert_eq!(proj.state, GuildRunState::Escalated);
    assert_eq!(proj.retries, 3);
    assert_eq!(proj.guardian_vetos.len(), 3);
}

#[test]
fn replay_guardian_3_retry_escalation_is_monotonic() {
    let events = MissionProjection::parse_jsonl(&load_fixture("session.v1.guardian-3-retry-escalation.jsonl")).unwrap();
    let proj = MissionProjection::from_events(&events);
    // Seq 6 attempts to overwrite ESCALATED -> APPROVED and must be ignored monotonically.
    assert_eq!(proj.state, GuildRunState::Escalated);
    assert_eq!(proj.retries, 3);
}

#[test]
fn replay_cooperative_cancel_skips_ignorable_event() {
    let events = MissionProjection::parse_jsonl(&load_fixture("session.v1.cooperative-cancel.jsonl")).unwrap();
    let proj = MissionProjection::from_events(&events);
    assert_eq!(proj.state, GuildRunState::Cancelled);
    assert!(proj.cancelled);
    assert!(proj.steps.is_empty(), "ignorable event seq=3 must be skipped");
    assert_eq!(proj.streamed_text, "Analizando resistencias...");
}

#[test]
fn replay_hitl_filter_bak_snapshot() {
    let events = MissionProjection::parse_jsonl(&load_fixture("session.v1.hitl-filter-bak.jsonl")).unwrap();
    let proj = MissionProjection::from_events(&events);
    assert_eq!(proj.state, GuildRunState::Approved);
    assert!(proj.pending_approval.is_none());
    assert_eq!(proj.approval_history.len(), 1);
    assert_eq!(proj.approval_history[0].decision, "allow");
}
