//! Parsing of delegate job lists (GET /v1/agents).
use airis_core::agents::{job, parse, view};
use airis_core::api::Error;
use serde_json::json;

#[test]
fn keeps_the_fields_the_board_uses() {
    let row = json!({
        "id": "3f1c9a0e", "task_id": "api-contract", "agent": "claude", "model": "opus",
        "state": "running", "workdir": "work/Relay", "depends_on": ["aa11", "bb22"],
        "depth": 2, "created": 1000, "updated": 2000,
    });
    let parsed = job(&row).expect("a complete job is kept");
    assert_eq!(parsed.id, "3f1c9a0e");
    assert_eq!(parsed.model.as_deref(), Some("opus"));
    assert_eq!(parsed.workdir.as_deref(), Some("work/Relay"));
    assert_eq!(parsed.depends_on, vec!["aa11", "bb22"]);
    assert_eq!((parsed.depth, parsed.created, parsed.updated), (2, 1000, 2000));
}

#[test]
fn empty_model_and_folder_are_none_and_missing_optional_fields_default() {
    let row = json!({"id": "x", "agent": "codex", "state": "queued", "model": "", "workdir": ""});
    let parsed = job(&row).unwrap();
    assert_eq!(parsed.model, None);
    assert_eq!(parsed.workdir, None);
    assert_eq!(parsed.task_id, "");
    assert!(parsed.depends_on.is_empty());
    assert_eq!((parsed.depth, parsed.created, parsed.updated), (0, 0, 0));
}

#[test]
fn a_job_without_id_agent_or_state_is_left_out() {
    assert!(job(&json!({"agent": "claude", "state": "running"})).is_none());
    assert!(job(&json!({"id": "x", "state": "running"})).is_none());
    assert!(job(&json!({"id": "x", "agent": "claude", "state": 3})).is_none());
    assert!(job(&json!("not an object")).is_none());
}

#[test]
fn parse_keeps_good_rows_and_drops_bad_ones() {
    let value = json!({"available": true, "jobs": [
        {"id": "a", "agent": "claude", "state": "succeeded"},
        {"agent": "claude", "state": "running"},
        {"id": "c", "agent": "codex", "state": "held", "depends_on": ["a", 7]},
    ]});
    let (available, jobs) = parse(&value).unwrap();
    assert!(available);
    assert_eq!(
        jobs.iter().map(|j| j.id.as_str()).collect::<Vec<_>>(),
        vec!["a", "c"]
    );
    assert_eq!(jobs[1].depends_on, vec!["a"], "non-text dependencies are skipped");
}

#[test]
fn parse_needs_a_jobs_list() {
    assert!(parse(&json!({"available": true})).is_none());
    assert!(parse(&json!({"jobs": "many"})).is_none());
}

#[test]
fn answered_daemon_gives_a_ready_view() {
    let v = view(Ok(
        json!({"available": true, "jobs": [{"id": "a", "agent": "claude", "state": "running"}]}),
    ));
    assert_eq!(v.status, "ready");
    assert_eq!(v.message, None);
    assert_eq!(v.jobs.len(), 1);
}

#[test]
fn daemon_that_does_not_answer_gives_unavailable_with_no_jobs() {
    let v = view(Ok(json!({"available": false, "jobs": []})));
    assert_eq!(v.status, "unavailable");
    assert!(v.message.unwrap().contains("not answering"));
    assert!(v.jobs.is_empty());
}

#[test]
fn unreadable_reply_is_an_error() {
    let v = view(Ok(json!({"nothing": true})));
    assert_eq!(v.status, "error");
    assert!(v.jobs.is_empty());
}

#[test]
fn older_server_offline_and_other_errors_map_to_their_status() {
    let old = view(Err(Error::Missing));
    assert_eq!(old.status, "old");
    assert!(old.message.unwrap().contains("Update the server"));
    assert_eq!(view(Err(Error::Offline)).status, "offline");
    assert_eq!(view(Err(Error::Unauthorized)).status, "error");
    let refused = view(Err(Error::Refused("Too busy.".into())));
    assert_eq!(refused.status, "error");
    assert_eq!(refused.message.as_deref(), Some("Too busy."));
}
