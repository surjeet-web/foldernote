//! Micro-benchmark for the storage engine. Runs the identical workload against
//! FolderNote 1.0 and 1.1 to produce the numbers in reports/benchmarks.md.
use fn_core::NoteRecord;
use fn_store::Store;
use std::hint::black_box;
use std::time::Instant;

fn main() {
    let dir = std::env::temp_dir().join(format!("fn-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store::open(&dir.join("bench.db")).unwrap();
    let n = 2_000usize;

    // 1. Bulk insert (folder + note + tag + FTS + version snapshot per note).
    let t = Instant::now();
    let mut uids = Vec::with_capacity(n);
    for i in 0..n {
        let uid = store
            .upsert_folder(&format!("/Users/demo/project-{i}"), "bench-vol", None, 1)
            .unwrap();
        let note = NoteRecord {
            folder_uid: uid.clone(),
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
            .unwrap();
        uids.push(uid);
    }
    let insert_ms = t.elapsed().as_secs_f64() * 1000.0;

    // 2. Search: 5 queries x 60 iterations (300 searches, limit 20).
    let queries = [
        "deployment runbook",
        "alpha",
        "budget forecast",
        "tag:ops status:active",
        "invoice",
    ];
    let t = Instant::now();
    for _ in 0..60 {
        for q in queries {
            let hits = store.search(q, 20).unwrap();
            black_box(hits.len());
        }
    }
    let search_ms = t.elapsed().as_secs_f64() * 1000.0;

    // 3. Point lookups by path (500).
    let t = Instant::now();
    for i in 0..500 {
        let path = format!("/Users/demo/project-{}", i * 3);
        let hit = store.get_note_by_path(&path, false).unwrap();
        black_box(hit.is_some());
    }
    let lookup_ms = t.elapsed().as_secs_f64() * 1000.0;

    // 4. Update existing notes 500 times (version snapshot + diff + FTS update).
    let t = Instant::now();
    for (i, uid) in uids.iter().take(500).enumerate() {
        let note = NoteRecord {
            folder_uid: uid.clone(),
            title: format!("Project {i} deployment runbook"),
            summary: "Updated budget forecast".into(),
            body_md: format!("Deployment runbook {i}\n\nupdated body alpha {i}"),
            status: Some("Active".into()),
            color: None,
            pinned: false,
            private: false,
            review_at: None,
            created_at: 1_700_000_000,
            updated_at: 1_700_100_000 + i as i64,
        };
        store.save_note(&note, &["ops".into()]).unwrap();
    }
    let update_ms = t.elapsed().as_secs_f64() * 1000.0;

    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
    println!(
        "{{\"bench\":\"fn-store\",\"notes\":{n},\"insert_ms\":{insert_ms:.2},\"search_300_ms\":{search_ms:.2},\"lookup_500_ms\":{lookup_ms:.2},\"update_500_ms\":{update_ms:.2}}}"
    );
}
