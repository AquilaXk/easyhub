//!   EASYHUB_RESTORE_DUMP=<dump.json> cargo run -p easyhub-migrate --example dump_corpus_messages
//!
//! `EASYHUB_MIGRATION_CORPUS` overrides the corpus path, as for the corpus gates.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "a one-shot recorder copies the corpus and writes its dump with blocking std::fs")]

use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

use easyhub_core_api::domain::ext::DocumentText;
use easyhub_core_api::domain::ext::ExtError;
use easyhub_core_api::domain::ext::PdfIntake;
use easyhub_migrate::framework::MigrationRoots;
use easyhub_migrate::index::IndexProjector;
use easyhub_migrate::run::MigrateOptions;
use easyhub_migrate::run::Migrator;
use easyhub_migrate::run::product_drivers;
use easyhub_migrate::session::context_blobs::OfficeExtractor;
use easyhub_migrate::session::target::read_sessions;
use easyhub_protocol::ThreadId;
use easyhub_store::schema::record::Form;
use serde_json::Value;
use serde_json::json;

/// `(scenario, data dir under the corpus)`, as `restored_rows_match_node` reads them.
const SCENARIOS: [(&str, &str); 2] = [("v145", "v145"), ("dev146", "dev146")];

struct StoreProjector;

impl IndexProjector for StoreProjector {
    fn project(&self, data: &Path, db: &Path, sessions: &[String]) -> Result<(), String> {
        easyhub_store::sqlite::project_index(data, db, sessions)
    }
}

/// The corpus scenarios recover no turn, so no context signature reads a document.
struct NoDocuments;

#[async_trait::async_trait]
impl DocumentText for NoDocuments {
    async fn office_text(&self, _: &ThreadId, filename: &str, _: &str) -> Result<Option<String>, ExtError> {
        unreachable!("the corpus signs no office document ({filename})")
    }
    async fn pdf_text(&self, _: &ThreadId, _: &str) -> Result<String, ExtError> {
        unreachable!("the migration extracts no PDF text")
    }
    async fn pdf_counts(&self, _: &ThreadId, _: &str) -> Result<PdfIntake, ExtError> {
        unreachable!("the migration counts no PDF")
    }
}

fn copy_tree(from: &Path, to: &Path) {
    for rel in easyhub_migrate::durable::walk_files(from).unwrap() {
        let dst = to.join(&rel);
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::copy(from.join(&rel), dst).unwrap();
    }
    std::fs::create_dir_all(to).unwrap();
}

fn main() {
    let out = std::env::var_os("EASYHUB_RESTORE_DUMP").expect("EASYHUB_RESTORE_DUMP names the dump file");
    let corpus = std::env::var_os("EASYHUB_MIGRATION_CORPUS").map(PathBuf::from).expect("EASYHUB_MIGRATION_CORPUS names the migration corpus");
    let mut dump = serde_json::Map::new();
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let office = OfficeExtractor { docs: Arc::new(NoDocuments), runtime: runtime.handle().clone() };
    for (scenario, data_rel) in SCENARIOS {
        let dir = tempfile::tempdir().unwrap();
        let roots = MigrationRoots { data: dir.path().join("data"), home: dir.path().join("home"), profile: None };
        copy_tree(&corpus.join(data_rel), &roots.data);
        copy_tree(&corpus.join("home"), &roots.home);
        let drivers = product_drivers(Arc::new(StoreProjector), office.clone());
        let complete = Migrator::new(roots.clone(), drivers, MigrateOptions::default()).run().unwrap();
        let sessions: serde_json::Map<String, Value> = read_sessions(&roots, &complete.manifest_sha256)
            .unwrap()
            .into_iter()
            .map(|(id, folded)| {
                let bodies = folded.rows.into_iter().filter(|r| r.form == Form::Message && r.archive.is_none()).map(|r| r.body).collect();
                (id, Value::Array(bodies))
            })
            .collect();
        let data_dir = corpus.join(data_rel).to_string_lossy().into_owned();
        dump.insert(scenario.into(), json!({"dataDir": data_dir, "sessions": sessions}));
    }
    std::fs::write(out, serde_json::to_vec(&Value::Object(dump)).unwrap()).unwrap();
}
