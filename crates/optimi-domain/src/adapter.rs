use crate::model::{
    ActivePowerPlan, AntiCheatState, PrinterPresence, ReadFailure, ServiceState, WindowsIdentity,
    WindowsVersion, WriteFailure,
};
use crate::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};

pub trait SystemAdapter: Send + Sync {
    fn windows_version(&self) -> Result<WindowsVersion, ReadFailure>;
    fn interactive_identity(&self) -> Result<WindowsIdentity, ReadFailure>;
    fn elevated_identity(&self) -> Result<WindowsIdentity, ReadFailure>;
    fn service_state(&self, service: &str) -> Result<ServiceState, ReadFailure>;
    fn active_power_plan(&self) -> Result<ActivePowerPlan, ReadFailure>;
    fn anti_cheat_state(&self) -> Result<AntiCheatState, ReadFailure>;
    fn printer_presence(&self) -> PrinterPresence;
    fn write_service_state(&self, service: &str, target: ServiceState) -> Result<(), WriteFailure>;
    fn registry_setting(&self, setting: RegistrySettingId)
    -> Result<RegistrySnapshot, ReadFailure>;
    fn write_registry_setting(
        &self,
        setting: RegistrySettingId,
        value: &RegistryData,
    ) -> Result<(), WriteFailure>;
    fn delete_registry_setting(&self, setting: RegistrySettingId) -> Result<(), WriteFailure>;
}
