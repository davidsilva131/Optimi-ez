#![cfg(windows)]

use std::process::Command;

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};
use optimi_windows::WindowsSystemAdapter;

const VM_WRITE_GATE: &str = "OPTIMI_VM_WRITE_TEST";
const FIXTURE_KEY: &str = r"HKCU\Software\Optimi-ez\SettingsFixture";
const FIXTURE_VALUE: &str = "ProvisionalValue";

#[test]
#[ignore = "requires disposable Windows 11 VM"]
fn preserves_the_exact_prior_registry_value_and_restores_absence() {
    require_vm_write_gate();
    let adapter = WindowsSystemAdapter;
    require_supported_windows(&adapter);
    let setting = RegistrySettingId::ProvisionalDwordFixture;
    reg(&["add", FIXTURE_KEY, "/f"]);
    reg(&["delete", FIXTURE_KEY, "/v", FIXTURE_VALUE, "/f"]);

    let absent = adapter
        .registry_setting(setting)
        .expect("the existing fixture key is readable");
    assert_eq!(absent, RegistrySnapshot::Absent);

    let prior = RegistryData::dword(0x2a);
    adapter
        .write_registry_setting(setting, &prior)
        .expect("the fixture value is writable under an existing key");
    let present = adapter
        .registry_setting(setting)
        .expect("the fixture value is readable");
    assert_eq!(present, RegistrySnapshot::present(prior.clone()));

    let target = RegistryData::dword(7);
    adapter
        .write_registry_setting(setting, &target)
        .expect("the fixture value is overwritable");
    assert_eq!(
        adapter
            .registry_setting(setting)
            .expect("the overwritten value is readable"),
        RegistrySnapshot::present(target)
    );

    adapter
        .write_registry_setting(setting, &prior)
        .expect("the exact prior value is restorable");
    assert_eq!(
        adapter
            .registry_setting(setting)
            .expect("the restored value is readable"),
        RegistrySnapshot::present(prior)
    );

    adapter
        .delete_registry_setting(setting)
        .expect("the fixture value is deletable");
    assert_eq!(
        adapter
            .registry_setting(setting)
            .expect("the deleted value reads as absent"),
        RegistrySnapshot::Absent
    );

    reg(&["delete", FIXTURE_KEY, "/f"]);
}

fn require_vm_write_gate() {
    let enabled = std::env::var(VM_WRITE_GATE).unwrap_or_default();
    assert_eq!(
        enabled, "1",
        "refusing to run: set {VM_WRITE_GATE}=1 only on a disposable Windows 11 VM"
    );
}

fn require_supported_windows(adapter: &impl SystemAdapter) {
    let version = adapter
        .windows_version()
        .expect("refusing to run: the Windows version must be readable");
    assert!(
        version.supports_current_release(),
        "refusing to run: this test requires Windows 11 Workstation build 22000 or later, found {version:?}"
    );
}

fn reg(arguments: &[&str]) {
    let output = Command::new("reg")
        .args(arguments)
        .output()
        .expect("the registry test fixture command runs");
    assert!(
        output.status.success(),
        "registry fixture command failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}
