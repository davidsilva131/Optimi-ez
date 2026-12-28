pub mod discovery_support;
pub mod journal;
pub mod journal_key;
mod printers;
mod registry;
mod security;

use std::mem::size_of;
use std::time::{Duration, Instant};

use optimi_domain::adapter::SystemAdapter;
use optimi_domain::model::{
    ActivePowerPlan, AntiCheatState, PrinterPresence, ReadFailure, ServiceRunState,
    ServiceStartType, ServiceState, WindowsIdentity, WindowsProductType, WindowsVersion,
    WriteFailure,
};
use optimi_domain::registry::{RegistryData, RegistrySettingId, RegistrySnapshot};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_MORE_DATA, ERROR_NO_MORE_FILES, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::Security::{
    GetTokenInformation, LookupAccountSidW, PSID, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Power::{PowerGetActiveScheme, PowerReadFriendlyName};
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTS_INFO_CLASS, WTSDomainName, WTSFreeMemory,
    WTSQuerySessionInformationW, WTSUserName,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
    ENUM_SERVICE_TYPE, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW, QueryServiceConfig2W,
    QueryServiceConfigW, QueryServiceStatus, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_AUTO_START,
    SERVICE_BOOT_START, SERVICE_CHANGE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
    SERVICE_CONTINUE_PENDING, SERVICE_CONTROL_CONTINUE, SERVICE_CONTROL_STOP,
    SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DEMAND_START, SERVICE_DISABLED, SERVICE_ERROR,
    SERVICE_NO_CHANGE, SERVICE_PAUSE_PENDING, SERVICE_PAUSED, SERVICE_QUERY_CONFIG,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START, SERVICE_START_PENDING,
    SERVICE_START_TYPE, SERVICE_STATUS, SERVICE_STATUS_CURRENT_STATE, SERVICE_STOP,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_SYSTEM_START, StartServiceW,
};
use windows::Win32::System::SystemInformation::{OSVERSIONINFOEXW, OSVERSIONINFOW};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{GUID, PCWSTR, PWSTR};

const PRODUCT_TYPE_WORKSTATION: u8 = 1;
const PRODUCT_TYPE_DOMAIN_CONTROLLER: u8 = 2;
const PRODUCT_TYPE_SERVER: u8 = 3;

const ANTI_CHEAT_PROCESSES: [&str; 4] = [
    "vgc.exe",
    "easyanticheat.exe",
    "easyanticheat_eos.exe",
    "beservice.exe",
];
const ANTI_CHEAT_SERVICES: [&str; 6] = [
    "vgc",
    "vgk",
    "EasyAntiCheat_EOS",
    "BEService",
    "BEDaisy",
    "BEDaisy.sys",
];
const SERVICE_STATE_TIMEOUT: Duration = Duration::from_secs(30);
const SERVICE_STATE_INITIAL_INTERVAL: Duration = Duration::from_millis(50);
const SERVICE_STATE_MAX_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsSystemAdapter;

impl SystemAdapter for WindowsSystemAdapter {
    fn windows_version(&self) -> Result<WindowsVersion, ReadFailure> {
        let mut info = OSVERSIONINFOEXW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOEXW>() as u32,
            ..Default::default()
        };
        let status =
            unsafe { RtlGetVersion(std::ptr::from_mut(&mut info).cast::<OSVERSIONINFOW>()) };
        if status.0 < 0 {
            return Err(ReadFailure::SystemError {
                code: status.0 as u32,
            });
        }
        Ok(WindowsVersion {
            major: info.dwMajorVersion,
            minor: info.dwMinorVersion,
            build: info.dwBuildNumber,
            product_type: product_type(info.wProductType),
        })
    }

    fn interactive_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        let account = wts_string(WTSUserName)?;
        let domain = wts_string(WTSDomainName)?;
        Ok(WindowsIdentity {
            account,
            domain: (!domain.is_empty()).then_some(domain),
        })
    }

    fn elevated_identity(&self) -> Result<WindowsIdentity, ReadFailure> {
        process_token_identity()
    }

    fn service_state(&self, service: &str) -> Result<ServiceState, ReadFailure> {
        let manager = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            .map_err(map_error)?;
        let name = wide_string(service);
        let handle = match unsafe {
            OpenServiceW(
                manager,
                PCWSTR(name.as_ptr()),
                SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG,
            )
        } {
            Ok(handle) => handle,
            Err(error) => {
                unsafe {
                    let _ = CloseServiceHandle(manager);
                }
                return Err(map_error(error));
            }
        };
        let result = read_service_state(handle);
        unsafe {
            let _ = CloseServiceHandle(handle);
            let _ = CloseServiceHandle(manager);
        }
        result
    }

    fn active_power_plan(&self) -> Result<ActivePowerPlan, ReadFailure> {
        let mut pointer: *mut GUID = std::ptr::null_mut();
        let status = unsafe { PowerGetActiveScheme(None, &mut pointer) };
        if status != ERROR_SUCCESS {
            return Err(map_read_code(status.0));
        }
        if pointer.is_null() {
            return Err(ReadFailure::InvalidData);
        }
        let guid = unsafe { *pointer };
        unsafe {
            LocalFree(Some(HLOCAL(pointer.cast())));
        }
        Ok(ActivePowerPlan {
            guid: format_guid(&guid),
            name: read_plan_name(&guid)?,
        })
    }

    fn anti_cheat_state(&self) -> Result<AntiCheatState, ReadFailure> {
        let process_live = anti_cheat_process_live()?;
        anti_cheat_state_from(
            process_live,
            ANTI_CHEAT_SERVICES
                .iter()
                .map(|service| self.service_state(service)),
        )
    }

    fn printer_presence(&self) -> PrinterPresence {
        printers::presence()
    }

    fn write_service_state(&self, service: &str, target: ServiceState) -> Result<(), WriteFailure> {
        let manager = unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
            .map_err(map_write_error)?;
        let name = wide_string(service);
        let access = SERVICE_CHANGE_CONFIG
            | SERVICE_START
            | SERVICE_STOP
            | SERVICE_QUERY_STATUS
            | SERVICE_QUERY_CONFIG;
        let handle = match unsafe { OpenServiceW(manager, PCWSTR(name.as_ptr()), access) } {
            Ok(handle) => handle,
            Err(error) => {
                unsafe {
                    let _ = CloseServiceHandle(manager);
                }
                return Err(map_write_error(error));
            }
        };
        let result = apply_service_state(handle, target);
        unsafe {
            let _ = CloseServiceHandle(handle);
            let _ = CloseServiceHandle(manager);
        }
        result
    }

    fn registry_setting(
        &self,
        setting: RegistrySettingId,
    ) -> Result<RegistrySnapshot, ReadFailure> {
        let definition = setting.definition();
        registry::read(definition.hive, definition.key_path, definition.value_name)
    }

    fn write_registry_setting(
        &self,
        setting: RegistrySettingId,
        value: &RegistryData,
    ) -> Result<(), WriteFailure> {
        let definition = setting.definition();
        registry::write(
            definition.hive,
            definition.key_path,
            definition.value_name,
            value,
        )
    }

    fn delete_registry_setting(&self, setting: RegistrySettingId) -> Result<(), WriteFailure> {
        let definition = setting.definition();
        registry::delete(definition.hive, definition.key_path, definition.value_name)
    }
}

fn process_token_identity() -> Result<WindowsIdentity, ReadFailure> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.map_err(map_error)?;
    let result = current_token_user(token);
    unsafe {
        let _ = CloseHandle(token);
    }
    result
}

fn current_token_user(token: HANDLE) -> Result<WindowsIdentity, ReadFailure> {
    let mut needed = 0u32;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return Err(ReadFailure::InvalidData);
    }
    let mut buffer = vec![0u8; needed as usize];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .map_err(map_error)?;
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    account_for_sid(user.User.Sid)
}

fn account_for_sid(sid: PSID) -> Result<WindowsIdentity, ReadFailure> {
    let mut name_length = 0u32;
    let mut domain_length = 0u32;
    let mut usage = SID_NAME_USE::default();
    let _ = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            None,
            &mut name_length,
            None,
            &mut domain_length,
            &mut usage,
        )
    };
    if name_length == 0 {
        return Err(ReadFailure::InvalidData);
    }
    let mut name = vec![0u16; name_length.max(1) as usize];
    let mut domain = vec![0u16; domain_length.max(1) as usize];
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_length,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_length,
            &mut usage,
        )
    }
    .map_err(map_error)?;
    let account =
        String::from_utf16(&name[..name_length as usize]).map_err(|_| ReadFailure::InvalidData)?;
    let domain = String::from_utf16(&domain[..domain_length as usize])
        .map_err(|_| ReadFailure::InvalidData)?;
    Ok(WindowsIdentity {
        account,
        domain: (!domain.is_empty()).then_some(domain),
    })
}

fn wts_string(class: WTS_INFO_CLASS) -> Result<String, ReadFailure> {
    let mut buffer = PWSTR::null();
    let mut bytes = 0u32;
    unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            class,
            &mut buffer,
            &mut bytes,
        )
    }
    .map_err(map_error)?;
    let value = unsafe { buffer.to_string() }.map_err(|_| ReadFailure::InvalidData);
    unsafe {
        WTSFreeMemory(buffer.0.cast());
    }
    value
}

fn read_service_state(handle: SC_HANDLE) -> Result<ServiceState, ReadFailure> {
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(handle, &mut status) }.map_err(map_error)?;

    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfigW(handle, None, 0, &mut needed) };
    if needed == 0 {
        return Err(ReadFailure::InvalidData);
    }
    let mut buffer = vec![0u64; (needed as usize).div_ceil(size_of::<u64>())];
    unsafe {
        QueryServiceConfigW(
            handle,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .map_err(map_error)?;
    let config = unsafe { &*buffer.as_ptr().cast::<QUERY_SERVICE_CONFIGW>() };

    let start_type = start_type(config.dwStartType);
    let delayed_start = if start_type == ServiceStartType::Automatic {
        read_delayed_start(handle)?
    } else {
        false
    };

    Ok(ServiceState {
        run_state: run_state(status.dwCurrentState),
        start_type,
        delayed_start,
    })
}

fn read_delayed_start(handle: SC_HANDLE) -> Result<bool, ReadFailure> {
    let mut info = SERVICE_DELAYED_AUTO_START_INFO::default();
    let mut needed = 0u32;
    let buffer = unsafe {
        std::slice::from_raw_parts_mut(
            std::ptr::from_mut(&mut info).cast::<u8>(),
            size_of::<SERVICE_DELAYED_AUTO_START_INFO>(),
        )
    };
    unsafe {
        QueryServiceConfig2W(
            handle,
            SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
            Some(buffer),
            &mut needed,
        )
    }
    .map_err(map_error)?;
    Ok(delayed_start_flag(&info))
}

fn delayed_start_flag(info: &SERVICE_DELAYED_AUTO_START_INFO) -> bool {
    info.fDelayedAutostart.as_bool()
}

fn delayed_start_info(delayed: bool) -> SERVICE_DELAYED_AUTO_START_INFO {
    SERVICE_DELAYED_AUTO_START_INFO {
        fDelayedAutostart: delayed.into(),
    }
}

fn write_delayed_start(handle: SC_HANDLE, delayed: bool) -> Result<(), WriteFailure> {
    let info = delayed_start_info(delayed);
    unsafe {
        ChangeServiceConfig2W(
            handle,
            SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
            Some(std::ptr::from_ref(&info).cast()),
        )
    }
    .map_err(map_write_error)
}

fn apply_service_state(handle: SC_HANDLE, target: ServiceState) -> Result<(), WriteFailure> {
    if !target.run_state.is_settled() {
        return Err(WriteFailure::UnsupportedTarget);
    }
    let start_type =
        service_start_type(target.start_type).ok_or(WriteFailure::UnsupportedTarget)?;
    unsafe {
        ChangeServiceConfigW(
            handle,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            start_type,
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map_err(map_write_error)?;
    if target.start_type == ServiceStartType::Automatic {
        write_delayed_start(handle, target.delayed_start)?;
    }
    match target.run_state {
        ServiceRunState::Running => ensure_running(handle),
        ServiceRunState::Stopped => ensure_stopped(handle),
        _ => Err(WriteFailure::UnsupportedTarget),
    }
}

fn ensure_running(handle: SC_HANDLE) -> Result<(), WriteFailure> {
    match current_state(handle)? {
        ServiceRunState::Running => Ok(()),
        ServiceRunState::StartPending | ServiceRunState::ContinuePending => {
            wait_for_state(handle, ServiceRunState::Running)
        }
        ServiceRunState::Paused => {
            control(handle, SERVICE_CONTROL_CONTINUE)?;
            wait_for_state(handle, ServiceRunState::Running)
        }
        _ => {
            unsafe { StartServiceW(handle, None) }.map_err(map_write_error)?;
            wait_for_state(handle, ServiceRunState::Running)
        }
    }
}

fn ensure_stopped(handle: SC_HANDLE) -> Result<(), WriteFailure> {
    match current_state(handle)? {
        ServiceRunState::Stopped => Ok(()),
        ServiceRunState::StopPending => wait_for_state(handle, ServiceRunState::Stopped),
        _ => {
            control(handle, SERVICE_CONTROL_STOP)?;
            wait_for_state(handle, ServiceRunState::Stopped)
        }
    }
}

fn control(handle: SC_HANDLE, command: u32) -> Result<(), WriteFailure> {
    let mut status = SERVICE_STATUS::default();
    unsafe { ControlService(handle, command, &mut status) }.map_err(map_write_error)
}

fn current_state(handle: SC_HANDLE) -> Result<ServiceRunState, WriteFailure> {
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(handle, &mut status) }.map_err(map_write_error)?;
    Ok(run_state(status.dwCurrentState))
}

struct Backoff {
    interval: Duration,
}

impl Backoff {
    fn new() -> Self {
        Self {
            interval: SERVICE_STATE_INITIAL_INTERVAL,
        }
    }

    fn next(&mut self) -> Duration {
        let interval = self.interval;
        self.interval = (self.interval * 2).min(SERVICE_STATE_MAX_INTERVAL);
        interval
    }
}

fn wait_for_state(handle: SC_HANDLE, expected: ServiceRunState) -> Result<(), WriteFailure> {
    let deadline = Instant::now() + SERVICE_STATE_TIMEOUT;
    let mut backoff = Backoff::new();
    loop {
        if current_state(handle)? == expected {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(WriteFailure::Timeout);
        }
        std::thread::sleep(backoff.next().min(remaining));
    }
}

fn service_start_type(value: ServiceStartType) -> Option<SERVICE_START_TYPE> {
    match value {
        ServiceStartType::Boot => Some(SERVICE_BOOT_START),
        ServiceStartType::System => Some(SERVICE_SYSTEM_START),
        ServiceStartType::Automatic => Some(SERVICE_AUTO_START),
        ServiceStartType::Manual => Some(SERVICE_DEMAND_START),
        ServiceStartType::Disabled => Some(SERVICE_DISABLED),
        ServiceStartType::Unknown => None,
    }
}

fn anti_cheat_state_from(
    process_live: bool,
    services: impl IntoIterator<Item = Result<ServiceState, ReadFailure>>,
) -> Result<AntiCheatState, ReadFailure> {
    let mut installed = process_live;
    let mut active = process_live;
    for state in services {
        match state {
            Ok(state) => {
                installed = true;
                match state.run_state {
                    ServiceRunState::Running => active = true,
                    ServiceRunState::Unknown => return Err(ReadFailure::InvalidData),
                    _ => {}
                }
            }
            Err(ReadFailure::NotFound) => {}
            Err(failure) => return Err(failure),
        }
    }
    Ok(AntiCheatState { active, installed })
}

fn anti_cheat_process_live() -> Result<bool, ReadFailure> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }.map_err(map_error)?;
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut live = false;
    if let Err(error) = unsafe { Process32FirstW(snapshot, &mut entry) } {
        unsafe {
            let _ = CloseHandle(snapshot);
        }
        return Err(map_error(error));
    }
    loop {
        if is_anti_cheat_process(&process_name(&entry)) {
            live = true;
            break;
        }
        match unsafe { Process32NextW(snapshot, &mut entry) } {
            Ok(()) => {}
            Err(error) => {
                let code = win32_code(error);
                if code == ERROR_NO_MORE_FILES.0 {
                    break;
                }
                unsafe {
                    let _ = CloseHandle(snapshot);
                }
                return Err(map_read_code(code));
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snapshot);
    }
    Ok(live)
}

fn process_name(entry: &PROCESSENTRY32W) -> String {
    let length = entry
        .szExeFile
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(entry.szExeFile.len());
    String::from_utf16_lossy(&entry.szExeFile[..length])
}

fn is_anti_cheat_process(name: &str) -> bool {
    ANTI_CHEAT_PROCESSES
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(name))
}

fn run_state(state: SERVICE_STATUS_CURRENT_STATE) -> ServiceRunState {
    if state.0 == SERVICE_STOPPED.0 {
        ServiceRunState::Stopped
    } else if state.0 == SERVICE_START_PENDING.0 {
        ServiceRunState::StartPending
    } else if state.0 == SERVICE_STOP_PENDING.0 {
        ServiceRunState::StopPending
    } else if state.0 == SERVICE_RUNNING.0 {
        ServiceRunState::Running
    } else if state.0 == SERVICE_CONTINUE_PENDING.0 {
        ServiceRunState::ContinuePending
    } else if state.0 == SERVICE_PAUSE_PENDING.0 {
        ServiceRunState::PausePending
    } else if state.0 == SERVICE_PAUSED.0 {
        ServiceRunState::Paused
    } else {
        ServiceRunState::Unknown
    }
}

fn start_type(value: SERVICE_START_TYPE) -> ServiceStartType {
    if value.0 == SERVICE_BOOT_START.0 {
        ServiceStartType::Boot
    } else if value.0 == SERVICE_SYSTEM_START.0 {
        ServiceStartType::System
    } else if value.0 == SERVICE_AUTO_START.0 {
        ServiceStartType::Automatic
    } else if value.0 == SERVICE_DEMAND_START.0 {
        ServiceStartType::Manual
    } else if value.0 == SERVICE_DISABLED.0 {
        ServiceStartType::Disabled
    } else {
        ServiceStartType::Unknown
    }
}

fn read_plan_name(guid: &GUID) -> Result<Option<String>, ReadFailure> {
    let mut size = 0u32;
    let status = unsafe { PowerReadFriendlyName(None, Some(guid), None, None, None, &mut size) };
    if status != ERROR_SUCCESS && status != ERROR_MORE_DATA {
        return Err(map_read_code(status.0));
    }
    if size == 0 {
        return Ok(None);
    }
    let mut buffer = vec![0u8; size as usize];
    let status = unsafe {
        PowerReadFriendlyName(
            None,
            Some(guid),
            None,
            None,
            Some(buffer.as_mut_ptr()),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(map_read_code(status.0));
    }
    let units: Vec<u16> = buffer
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    let name = String::from_utf16(&units).map_err(|_| ReadFailure::InvalidData)?;
    Ok(Some(name))
}

fn format_guid(guid: &GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7]
    )
}

fn wide_string(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn product_type(raw: u8) -> WindowsProductType {
    match raw {
        PRODUCT_TYPE_WORKSTATION => WindowsProductType::Workstation,
        PRODUCT_TYPE_DOMAIN_CONTROLLER | PRODUCT_TYPE_SERVER => WindowsProductType::Server,
        _ => WindowsProductType::Unknown,
    }
}

fn win32_code(error: windows::core::Error) -> u32 {
    let hresult = error.code().0 as u32;
    if hresult & 0xFFFF_0000 == 0x8007_0000 {
        hresult & 0xFFFF
    } else {
        hresult
    }
}

fn map_error(error: windows::core::Error) -> ReadFailure {
    map_read_code(win32_code(error))
}

fn map_write_error(error: windows::core::Error) -> WriteFailure {
    match win32_code(error) {
        5 => WriteFailure::AccessDenied,
        2 | 3 | 1060 => WriteFailure::NotFound,
        code => WriteFailure::SystemError { code },
    }
}

fn map_read_code(code: u32) -> ReadFailure {
    match code {
        5 => ReadFailure::AccessDenied,
        2 | 3 | 1060 => ReadFailure::NotFound,
        _ => ReadFailure::SystemError { code },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_windows_product_type() {
        assert_eq!(product_type(1), WindowsProductType::Workstation);
        assert_eq!(product_type(2), WindowsProductType::Server);
        assert_eq!(product_type(3), WindowsProductType::Server);
        assert_eq!(product_type(0), WindowsProductType::Unknown);
    }

    fn service_state(run_state: ServiceRunState) -> ServiceState {
        ServiceState {
            run_state,
            start_type: ServiceStartType::Manual,
            delayed_start: false,
        }
    }

    #[test]
    fn monitors_every_supported_anti_cheat_service_and_driver_signal() {
        for signal in [
            "vgc",
            "vgk",
            "EasyAntiCheat_EOS",
            "BEService",
            "BEDaisy",
            "BEDaisy.sys",
        ] {
            assert!(
                ANTI_CHEAT_SERVICES.contains(&signal),
                "missing monitored anti-cheat service {signal}"
            );
        }
    }

    #[test]
    fn matches_every_supported_anti_cheat_process_without_case_sensitivity() {
        for name in [
            "vgc.exe",
            "VGC.EXE",
            "EasyAntiCheat_EOS.exe",
            "easyanticheat_eos.exe",
            "EasyAntiCheat.exe",
            "BEService.exe",
        ] {
            assert!(
                is_anti_cheat_process(name),
                "anti-cheat process {name} was not recognized"
            );
        }
        assert!(!is_anti_cheat_process("explorer.exe"));
    }

    #[test]
    fn installed_but_stopped_signals_are_inactive_components() {
        let states = ANTI_CHEAT_SERVICES
            .iter()
            .map(|_| Ok(service_state(ServiceRunState::Stopped)));

        let state = anti_cheat_state_from(false, states).expect("stopped signals are readable");

        assert_eq!(
            state,
            AntiCheatState {
                active: false,
                installed: true
            }
        );
    }

    #[test]
    fn every_running_service_signal_blocks_apply() {
        for running in ANTI_CHEAT_SERVICES {
            let states = ANTI_CHEAT_SERVICES.iter().map(|signal| {
                if *signal == running {
                    Ok(service_state(ServiceRunState::Running))
                } else {
                    Err(ReadFailure::NotFound)
                }
            });

            let state = anti_cheat_state_from(false, states).expect("running signal is readable");

            assert_eq!(
                state,
                AntiCheatState {
                    active: true,
                    installed: true
                },
                "running service {running} must block"
            );
        }
    }

    #[test]
    fn a_live_anti_cheat_process_blocks_apply() {
        let state =
            anti_cheat_state_from(true, std::iter::empty()).expect("a live process is readable");

        assert_eq!(
            state,
            AntiCheatState {
                active: true,
                installed: true
            }
        );
    }

    #[test]
    fn absent_anti_cheat_signals_are_inactive_and_not_installed() {
        let states = ANTI_CHEAT_SERVICES
            .iter()
            .map(|_| Err(ReadFailure::NotFound));

        let state = anti_cheat_state_from(false, states).expect("absent services are not failures");

        assert_eq!(
            state,
            AntiCheatState {
                active: false,
                installed: false
            }
        );
    }

    #[test]
    fn unknown_service_state_fails_closed() {
        let result = anti_cheat_state_from(false, [Ok(service_state(ServiceRunState::Unknown))]);

        assert_eq!(result, Err(ReadFailure::InvalidData));
    }

    #[test]
    fn failed_service_queries_fail_closed() {
        for failure in [
            ReadFailure::AccessDenied,
            ReadFailure::InvalidData,
            ReadFailure::SystemError { code: 5 },
        ] {
            let result = anti_cheat_state_from(
                false,
                [Ok(service_state(ServiceRunState::Stopped)), Err(failure)],
            );

            assert_eq!(result, Err(failure));
        }
    }

    #[test]
    fn maps_every_writable_start_type() {
        assert_eq!(
            service_start_type(ServiceStartType::Automatic),
            Some(SERVICE_AUTO_START)
        );
        assert_eq!(
            service_start_type(ServiceStartType::Manual),
            Some(SERVICE_DEMAND_START)
        );
        assert_eq!(
            service_start_type(ServiceStartType::Disabled),
            Some(SERVICE_DISABLED)
        );
        assert_eq!(service_start_type(ServiceStartType::Unknown), None);
    }

    #[test]
    fn maps_the_delayed_auto_start_flag_in_both_directions() {
        assert!(!delayed_start_flag(&delayed_start_info(false)));
        assert!(delayed_start_flag(&delayed_start_info(true)));
        assert!(!delayed_start_flag(
            &SERVICE_DELAYED_AUTO_START_INFO::default()
        ));
    }

    #[test]
    fn service_state_backoff_grows_to_a_cap_and_outlasts_five_seconds() {
        let mut backoff = Backoff::new();

        assert_eq!(backoff.next(), Duration::from_millis(50));
        assert_eq!(backoff.next(), Duration::from_millis(100));
        assert_eq!(backoff.next(), Duration::from_millis(200));
        assert_eq!(backoff.next(), Duration::from_millis(400));
        assert_eq!(backoff.next(), Duration::from_millis(800));
        assert_eq!(backoff.next(), Duration::from_secs(1));
        assert_eq!(backoff.next(), Duration::from_secs(1));
        assert!(SERVICE_STATE_TIMEOUT > Duration::from_secs(5));
    }

    #[test]
    fn only_running_and_stopped_are_settled_run_states() {
        assert!(ServiceRunState::Running.is_settled());
        assert!(ServiceRunState::Stopped.is_settled());
        for state in [
            ServiceRunState::StartPending,
            ServiceRunState::StopPending,
            ServiceRunState::ContinuePending,
            ServiceRunState::PausePending,
            ServiceRunState::Paused,
            ServiceRunState::Unknown,
        ] {
            assert!(!state.is_settled());
        }
    }
}
