//! `ductus export` / `ductus import`'s tables (1.1.8): everything moved comes back as it was, an
//! older database's export gets the later migrations, and every table is decided. Skipped unless
//! DUCTUS_TEST_DATABASE_URL is set.

use ductus_store::{MOVED, NOT_MOVED, Store, testing::TestSchema};

/// Every row of `table`, as JSON text, sorted: what a comparison of two databases reads.
async fn rows(url: &str, table: &str) -> Vec<String> {
    let store = Store::connect_read_only(url).await.unwrap();
    let mut snapshot = store.snapshot().await.unwrap();
    let columns = snapshot.columns(table).await.unwrap();
    let mut all = Vec::new();
    snapshot
        .rows(table, &columns, 3, |page| {
            all.extend(page.iter().cloned());
            Ok(())
        })
        .await
        .unwrap();
    all.sort();
    all
}

/// A database at 0045 (1.1.4's), filled the way engines fill one: what a move from an older engine
/// carries. Ids are left to the database except where a foreign key names one.
const FILLED: &str = "
    INSERT INTO users (username, display_name, email, role, permissions, password_hash, second_factor_key,
                       recovery_codes, created_at)
    VALUES ('ana', 'Ana Ruiz', 'ana@hospital.org', 2, '{payloads,audit}', '$argon2id$v=19$m=19456,t=2,p=1$abc$def',
            '\\x0102030405060708090a0b0c0d', ARRAY['\\x00ff'::bytea, '\\xff00'::bytea], '2026-01-02 03:04:05.123456+00'),
           ('ben', 'Ben', '', 0, '{}', NULL, NULL, '{}', now());
    INSERT INTO user_names (user_id, kind, value) SELECT id, 'email', 'ana@old.org' FROM users WHERE username = 'ana';
    INSERT INTO user_settings (user_id, theme, colors) SELECT id, 'custom', '{\"accent\": \"#123456\"}' FROM users WHERE username = 'ana';
    INSERT INTO api_tokens (name, role, hash, user_id, permissions)
    SELECT 'ci', 1, '\\xdeadbeef', id, '{payloads}' FROM users WHERE username = 'ana';
    INSERT INTO audit_log (actor_kind, actor_name, via, ip, action, subject, detail)
    VALUES ('user', 'ana', 'session', '10.1.2.3', 'destination.pause', 'adt/epic', '{\"reason\": \"partner down\\nback at 9\"}');
    INSERT INTO destinations (interface, name) VALUES ('adt', 'epic'), ('adt', 'lab');
    INSERT INTO destination_activity (destination_id, paused_at, paused_by, pause_reason, baseline_inflow)
    SELECT id, now(), 'ana', 'partner down', ARRAY[1.5, NULL, 2.25]::real[] FROM destinations WHERE name = 'epic';
    INSERT INTO interface_activity (interface, watched_since, last_received, link_paused_at, link_paused_by)
    VALUES ('adt', now() - interval '3 days', now(), now(), 'ana');
    INSERT INTO key_pauses (destination_id, key, quarantine, reason, paused_by)
    SELECT id, 'MRN-123', false, 'chart merge', 'ana' FROM destinations WHERE name = 'lab';
    INSERT INTO source_state (interface, key, value) VALUES ('labs', 'file:lab.csv', '{\"offset\": 1234, \"done\": false}');
    INSERT INTO dedupe_keys (interface, key, seen_at) VALUES ('adt', 'MRN-1|A01|20260101', now());
    INSERT INTO alert_state (key, interface, destination, state, severity, since, silenced_until, silenced_by, silence_reason)
    VALUES ('dest:adt/epic', 'adt', 'epic', 'stalled', 'critical', now(), now() + interval '2 hours', 'ana', 'known');
";

#[tokio::test]
async fn a_database_comes_back_as_it_was_with_the_later_migrations() {
    let Some(url) = std::env::var("DUCTUS_TEST_DATABASE_URL").ok() else { return };
    let (from, to) =
        (TestSchema::new(&url, "export_from").await.unwrap(), TestSchema::new(&url, "export_to").await.unwrap());
    let (from_url, to_url) = (from.url_alone(), to.url_alone());

    let old = Store::connect_read_only(&from_url).await.unwrap();
    old.migrate_to(Some(45)).await.unwrap();
    assert_eq!(old.schema_version().await.unwrap(), Some(45));
    from.run(&format!("SET search_path = {}; {FILLED}", from.name())).await.unwrap();
    assert!(old.waiting_deliveries().await.unwrap().is_empty());

    // Every table is decided, once.
    let present = old.table_names().await.unwrap();
    for table in &present {
        let moved = MOVED.contains(&table.as_str());
        let not = NOT_MOVED.iter().any(|(t, _)| t == table);
        assert!(moved ^ not, "`{table}`: put it in MOVED or NOT_MOVED (export.rs), not both or neither");
    }

    // Export, as `ductus export` reads it.
    let mut pages = Vec::new();
    let mut snapshot = old.snapshot().await.unwrap();
    for &table in MOVED.iter().filter(|t| present.iter().any(|p| p == *t)) {
        let columns = snapshot.columns(table).await.unwrap();
        snapshot
            .rows(table, &columns, 2, |rows| {
                pages.push((table, columns.clone(), rows.to_vec()));
                Ok(())
            })
            .await
            .unwrap();
    }
    drop(snapshot);

    // Import into a new database: to 0045, the rows, then the rest.
    let new = Store::connect_read_only(&to_url).await.unwrap();
    assert_eq!(new.not_new(45).await.unwrap(), None, "a new database");
    new.migrate_to(Some(45)).await.unwrap();
    assert_eq!(new.not_new(45).await.unwrap(), None, "made by an import that failed: still empty");
    let mut import = new.begin_import().await.unwrap();
    for (table, columns, rows) in &pages {
        import.insert(table, columns, rows).await.unwrap();
    }
    import.finish().await.unwrap();
    new.migrate_to(None).await.unwrap();
    assert_eq!(new.schema_version().await.unwrap(), Some(ductus_store::latest_schema()));

    for &table in MOVED.iter().filter(|t| present.iter().any(|p| p == *t)) {
        assert_eq!(rows(&to_url, table).await, rows(&from_url, table).await, "{table}");
    }
    let what = new.not_new(45).await.unwrap().expect("it has rows now");
    assert!(what.contains("past the export's"), "{what}");
    assert!(new.not_new(ductus_store::latest_schema()).await.unwrap().unwrap().contains("users"));

    // Each counter moved past the ids imported: the next user and destination get new ones.
    to.run(&format!(
        "SET search_path = {}; INSERT INTO users (username, role) VALUES ('cy', 0); \
         INSERT INTO destinations (interface, name) VALUES ('orm', 'epic')",
        to.name()
    ))
    .await
    .unwrap();
    let users = rows(&to_url, "users").await;
    assert_eq!(users.len(), 3);
    assert!(users.iter().any(|u| u.contains("\"id\":3") && u.contains("\"cy\"")), "{users:?}");

    // An import writes nothing when a page fails: the transaction is rolled back.
    let again = TestSchema::new(&url, "export_again").await.unwrap();
    let store = Store::connect_read_only(&again.url_alone()).await.unwrap();
    store.migrate_to(Some(45)).await.unwrap();
    let mut import = store.begin_import().await.unwrap();
    let (_, columns, rows_) = &pages[0];
    import.insert("users", columns, rows_).await.unwrap();
    let e = import.insert("messages", columns, rows_).await.unwrap_err();
    assert!(format!("{e:#}").contains("doesn't import"), "{e:#}");
    drop(import);
    assert_eq!(store.not_new(45).await.unwrap(), None, "nothing was kept");

    for schema in [from, to, again] {
        schema.forget().await.unwrap();
    }
}
