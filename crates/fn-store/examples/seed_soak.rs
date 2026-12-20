//! Seeds a database with synthetic notes for resource-usage profiling.
//! Usage: cargo run --release -p fn-store --example seed_soak -- <db-path> [count]
use fn_core::NoteRecord;
use fn_store::Store;
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let db = PathBuf::from(args.next().expect("db path"));
    let count: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(10_000);
    let mut store = Store::open(&db).expect("open db");
    for i in 0..count {
        let uid = store
            .upsert_folder(&format!("/tmp/fn-soak/project-{i}"), "soak-vol", None, 1)
            .expect("folder");
        let note = NoteRecord {
            folder_uid: uid,
            title: format!("Project {i} deployment runbook"),
            summary: format!("Quarterly budget forecast and ops notes for project {i}"),
            body_md: format!(
                "Deployment runbook {i}\n\n- [ ] review budget forecast\n- [x] invoice client {i}\n\nalpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu"
            ),
            status: Some("Active".into()),
            color: None,
            pinned: i % 17 == 0,
            private: false,
            review_at: None,
            created_at: 1_700_000_000,
            updated_at: 1_700_000_000 + i as i64,
        };
        store
            .save_note(&note, &["ops".into(), "finance".into()])
            .expect("note");
    }
    println!("seeded {count} notes into {}", db.display());
}
