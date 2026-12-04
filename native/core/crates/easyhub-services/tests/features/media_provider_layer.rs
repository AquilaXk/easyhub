//! What the media lanes take from the chat providers: the Codex model rows, the client identity and the late-bound login
//! check.

use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use easyhub_core_api::domain::provider::ModelRecord;
use easyhub_services::media::accounts::AccountProbe;
use easyhub_services::media::catalog::CatalogFailure;
use easyhub_services::media::lanes::CatalogRows;
use easyhub_services::media::provider_layer::{CODEX_NOT_AUTHENTICATED, CodexProviderSession, LateProbe, PROBE_UNBOUND, codex_row};
use serde_json::{Value, json};

#[test]
fn a_codex_row_carries_the_names_and_the_catalogs_own_word_on_the_image_tool() {
    let mut record = ModelRecord::new("gpt-5.1");
    assert_eq!(codex_row(&record), json!({"id": "gpt-5.1"}));
    record.name = Some("gpt-5.1".into());
    record.display_name = Some("GPT 5.1".into());
    record.raw = Some(json!({"supports_image_generation": true, "supported_tools": ["image_generation", {"type": "web_search"}, {"nothing": 1}, ""]}));
    assert_eq!(
        codex_row(&record),
        json!({"id": "gpt-5.1", "name": "gpt-5.1", "display": "GPT 5.1", "supportsImageGeneration": true, "supportedTools": ["image_generation", "web_search"]})
    );
    record.raw = Some(json!({"supports_image_generation": "yes", "supported_tools": "image_generation"}));
    assert_eq!(codex_row(&record)["supportsImageGeneration"], Value::Null, "only a boolean is a statement");
    assert!(codex_row(&record).get("supportedTools").is_none());
}

#[test]
fn the_codex_originator_is_the_environment_override_else_codex_cli_rs_read_at_each_call() {
    let env = Arc::new(Mutex::new(None::<String>));
    let read = env.clone();
    let originator = CodexProviderSession::originator_of(Arc::new(move |name| {
        assert_eq!(name, "EASYHUB_CODEX_ORIGINATOR");
        read.lock().unwrap().clone()
    }));
    assert_eq!(originator.get(), "codex_cli_rs");
    *env.lock().unwrap() = Some("  easyhub  ".into());
    assert_eq!(originator.get(), "easyhub");
    *env.lock().unwrap() = Some("   ".into());
    assert_eq!(originator.get(), "codex_cli_rs", "a blank override is no override");
}

struct Signed;

#[async_trait]
impl AccountProbe for Signed {
    async fn authenticated(&self, _: &str, _: Option<&Path>) -> bool {
        true
    }
    async fn models(&self, _: &str, _: Option<&Path>) -> Result<CatalogRows, CatalogFailure> {
        Ok(CatalogRows::default())
    }
}

#[test]
fn the_login_check_is_bound_once_and_reading_it_unbound_says_so() {
    let late = LateProbe::default();
    assert_eq!(late.bound().err().map(|e| e.message), Some(PROBE_UNBOUND.to_owned()));
    assert!(late.bind(Arc::new(Signed)).is_ok());
    assert!(late.bind(Arc::new(Signed)).is_err(), "a second bind is refused");
    let shared = late.clone();
    assert!(shared.bound().is_ok(), "a clone sees the bind");
    assert!(CODEX_NOT_AUTHENTICATED.contains("not authenticated"));
}
