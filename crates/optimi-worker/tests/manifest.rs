const MANIFEST: &str = include_str!("../worker.manifest");

#[test]
fn the_worker_manifest_requires_administrator_without_ui_access() {
    assert!(MANIFEST.contains(r#"level="requireAdministrator""#));
    assert!(MANIFEST.contains(r#"uiAccess="false""#));
}
