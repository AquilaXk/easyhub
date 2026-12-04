//! `status providers`: the quota switch is on unless the config says false.

use std::sync::Arc;

use easyhub_core_config::config::Config;
use easyhub_rt::LaneToken as _;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::provider_status::QuotaAutoResumeSetting;

#[tokio::test]
async fn the_quota_switch_is_on_unless_the_config_says_false() {
    use easyhub_core_api::mock::MockStatePublisher;
    use easyhub_core_config::config::ConfigLanes;
    let dir = tempfile::tempdir().unwrap();
    let tokens = easyhub_rt::testing::tokens();
    let lanes = ConfigLanes { read: tokens.interactive_io, write: tokens.durability_io };
    // Node: `readSection('quotaResume')?.autoResume !== false`; `quotaResume` is a section of the file's root, beside `agent`.
    for (root, want) in [
        (json!({}), true),
        (json!({ "quotaResume": {} }), true),
        (json!({ "quotaResume": { "autoResume": true } }), true),
        (json!({ "quotaResume": { "autoResume": null } }), true),
        (json!({ "quotaResume": { "autoResume": 0 } }), true),
        (json!({ "quotaResume": { "autoResume": false } }), false),
    ] {
        let path = dir.path().join("easyhub-config.json");
        let bytes = serde_json::to_vec(&root).unwrap();
        let file = path.clone();
        tokens
            .durability_io
            .submit(&CancellationToken::new(), move |lane| easyhub_statefile::write_file(lane, &file, &bytes, &easyhub_statefile::Opts::default()))
            .unwrap()
            .await
            .unwrap()
            .unwrap();
        let (config, _) = Config::open(path, Arc::new(MockStatePublisher::default()), lanes).await.unwrap();
        assert_eq!(QuotaAutoResumeSetting::enabled(&config), want, "{root}");
    }
}
