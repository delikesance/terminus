use super::*;

#[test]
fn apply_os_detected_updates_host_row() {
    let mut hosts = vec![HostRow {
        id: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".into(),
        name: "box".into(),
        hostname: "box.example".into(),
        port: 22,
        username: "u".into(),
        auth_method: "key".into(),
        identity_id: None,
        group_id: None,
        tags: Vec::new(),
        notes: String::new(),
        sort_order: 0,
        os_id: None,
        updated_at: Utc::now(),
    }];
    assert!(apply_os_detected(
        &mut hosts,
        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "nixos"
    ));
    assert_eq!(hosts[0].os_id.as_deref(), Some("nixos"));
    assert!(!apply_os_detected(
        &mut hosts,
        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        "nixos"
    ));
    assert!(!apply_os_detected(&mut hosts, "missing", "ubuntu"));
    assert!(!apply_os_detected(
        &mut hosts,
        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        ""
    ));
}

/// A host edited or deleted while its probe was on the network stays so.
#[test]
fn storing_the_os_keeps_changes_made_during_the_probe() {
    let dir =
        std::env::temp_dir().join(format!("terminus-probe-row-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let store = Store::open(dir).await.unwrap();
        let now = Utc::now();
        let before = Host {
            id: uuid::Uuid::new_v4(),
            name: "old name".into(),
            hostname: "box.example".into(),
            port: 22,
            username: "u".into(),
            auth_method: "key".into(),
            password: None,
            identity_id: None,
            group_id: None,
            tags: Vec::new(),
            notes: String::new(),
            os_id: None,
            sort_order: 0,
            created_at: now,
            updated_at: now,
            deleted_at: None,
        };
        store.upsert_host(&before).await.unwrap();

        let renamed = Host {
            name: "new name".into(),
            ..before.clone()
        };
        store.upsert_host(&renamed).await.unwrap();
        store_os_id(&store, before.clone(), "nixos").await.unwrap();
        let hosts = store.list_hosts().await.unwrap();
        assert_eq!(hosts[0].name, "new name");
        assert_eq!(hosts[0].os_id.as_deref(), Some("nixos"));

        store.delete_host(before.id).await.unwrap();
        store_os_id(&store, before, "debian").await.unwrap();
        assert!(store.list_hosts().await.unwrap().is_empty(), "resurrected");
    });
}
