use optimi_domain::model::{ReadFailure, WriteFailure};
use optimi_domain::registry::{RegistryData, RegistryHive, RegistrySnapshot, RegistryValueType};
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY,
    REG_DWORD, REG_EXPAND_SZ, REG_MULTI_SZ, REG_QWORD, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

pub(crate) fn read(
    hive: RegistryHive,
    key_path: &str,
    value_name: &str,
) -> Result<RegistrySnapshot, ReadFailure> {
    let key = open_key(hive, key_path, KEY_QUERY_VALUE).map_err(map_read)?;
    let result = query_value(key, value_name);
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

pub(crate) fn write(
    hive: RegistryHive,
    key_path: &str,
    value_name: &str,
    value: &RegistryData,
) -> Result<(), WriteFailure> {
    let key = open_key(hive, key_path, KEY_SET_VALUE).map_err(map_write)?;
    let name = wide(value_name);
    let value_type = native_type(value.value_type);
    let status = unsafe {
        RegSetValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            value_type,
            Some(value.bytes.as_slice()),
        )
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(map_write(status.0))
    }
}

pub(crate) fn delete(
    hive: RegistryHive,
    key_path: &str,
    value_name: &str,
) -> Result<(), WriteFailure> {
    let key = open_key(hive, key_path, KEY_SET_VALUE).map_err(map_write)?;
    let name = wide(value_name);
    let status = unsafe { RegDeleteValueW(key, PCWSTR(name.as_ptr())) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(map_write(status.0))
    }
}

fn open_key(
    hive: RegistryHive,
    key_path: &str,
    access: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Result<HKEY, u32> {
    let path = wide(key_path);
    let mut key = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            native_hive(hive),
            PCWSTR(path.as_ptr()),
            None,
            access,
            &mut key,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(key)
    } else {
        Err(status.0)
    }
}

fn native_hive(hive: RegistryHive) -> HKEY {
    match hive {
        RegistryHive::CurrentUser => HKEY_CURRENT_USER,
        RegistryHive::LocalMachine => HKEY_LOCAL_MACHINE,
    }
}

fn query_value(key: HKEY, value_name: &str) -> Result<RegistrySnapshot, ReadFailure> {
    let name = wide(value_name);
    let mut raw_type = REG_VALUE_TYPE::default();
    let mut size = 0u32;
    let status = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR(name.as_ptr()),
            None,
            Some(&mut raw_type),
            None,
            Some(&mut size),
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(RegistrySnapshot::Absent);
    }
    if status != ERROR_SUCCESS && status != windows::Win32::Foundation::ERROR_MORE_DATA {
        return Err(map_read(status.0));
    }
    let value_type = value_type_of(raw_type)?;
    let mut bytes = vec![0u8; size as usize];
    if size > 0 {
        let status = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                Some(&mut raw_type),
                Some(bytes.as_mut_ptr()),
                Some(&mut size),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(map_read(status.0));
        }
        bytes.truncate(size as usize);
    }
    Ok(RegistrySnapshot::Present {
        value: RegistryData { value_type, bytes },
    })
}

fn value_type_of(value_type: REG_VALUE_TYPE) -> Result<RegistryValueType, ReadFailure> {
    if value_type == REG_DWORD {
        Ok(RegistryValueType::Dword)
    } else if value_type == REG_QWORD {
        Ok(RegistryValueType::Qword)
    } else if value_type == REG_SZ {
        Ok(RegistryValueType::Sz)
    } else if value_type == REG_EXPAND_SZ {
        Ok(RegistryValueType::ExpandSz)
    } else if value_type == REG_MULTI_SZ {
        Ok(RegistryValueType::MultiSz)
    } else if value_type == REG_BINARY {
        Ok(RegistryValueType::Binary)
    } else {
        Err(ReadFailure::InvalidData)
    }
}

fn native_type(value_type: RegistryValueType) -> REG_VALUE_TYPE {
    match value_type {
        RegistryValueType::Dword => REG_DWORD,
        RegistryValueType::Qword => REG_QWORD,
        RegistryValueType::Sz => REG_SZ,
        RegistryValueType::ExpandSz => REG_EXPAND_SZ,
        RegistryValueType::MultiSz => REG_MULTI_SZ,
        RegistryValueType::Binary => REG_BINARY,
    }
}

fn map_read(code: u32) -> ReadFailure {
    match code {
        code if code == ERROR_ACCESS_DENIED.0 => ReadFailure::AccessDenied,
        code if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0 => {
            ReadFailure::NotFound
        }
        code => ReadFailure::SystemError { code },
    }
}

fn map_write(code: u32) -> WriteFailure {
    match code {
        code if code == ERROR_ACCESS_DENIED.0 => WriteFailure::AccessDenied,
        code if code == ERROR_FILE_NOT_FOUND.0 || code == ERROR_PATH_NOT_FOUND.0 => {
            WriteFailure::NotFound
        }
        code => WriteFailure::SystemError { code },
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_native_type_round_trips_through_its_constant() {
        for value_type in [
            RegistryValueType::Dword,
            RegistryValueType::Qword,
            RegistryValueType::Sz,
            RegistryValueType::ExpandSz,
            RegistryValueType::MultiSz,
            RegistryValueType::Binary,
        ] {
            assert_eq!(
                value_type_of(native_type(value_type)).expect("native type is supported"),
                value_type
            );
        }
    }

    #[test]
    fn an_unsupported_native_type_is_an_invalid_read() {
        assert_eq!(
            value_type_of(REG_VALUE_TYPE(0)),
            Err(ReadFailure::InvalidData)
        );
    }

    #[test]
    fn access_denied_and_missing_paths_map_to_distinct_failures() {
        assert_eq!(map_read(ERROR_ACCESS_DENIED.0), ReadFailure::AccessDenied);
        assert_eq!(map_read(ERROR_FILE_NOT_FOUND.0), ReadFailure::NotFound);
        assert_eq!(map_read(ERROR_PATH_NOT_FOUND.0), ReadFailure::NotFound);
        assert_eq!(map_write(ERROR_ACCESS_DENIED.0), WriteFailure::AccessDenied);
        assert_eq!(map_write(ERROR_FILE_NOT_FOUND.0), WriteFailure::NotFound);
    }
}
