use std::path::PathBuf;

use optimi_domain::registry::RegistryHive;
use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
    ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
    REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegEnumValueW,
    RegOpenKeyExW, RegQueryInfoKeyW,
};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::core::{PCWSTR, PWSTR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryAccessError {
    AccessDenied,
    InvalidData,
    Unexpected { code: u32 },
}

pub fn registry_string_values(
    hive: RegistryHive,
    key_path: &str,
) -> Result<Option<Vec<(String, String)>>, RegistryAccessError> {
    let Some(key) = open_key(hive, key_path, KEY_QUERY_VALUE)? else {
        return Ok(None);
    };
    let result = read_string_values(key);
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

pub fn registry_subkey_names(
    hive: RegistryHive,
    key_path: &str,
) -> Result<Option<Vec<String>>, RegistryAccessError> {
    let Some(key) = open_key(hive, key_path, KEY_ENUMERATE_SUB_KEYS)? else {
        return Ok(None);
    };
    let result = read_subkey_names(key);
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

pub fn fixed_drive_roots() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    let mut roots = Vec::new();
    for index in 0..26u32 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = char::from(b'A' + index as u8);
        let root = format!("{letter}:\\");
        let wide = wide_string(&root);
        if unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) } == DRIVE_FIXED {
            roots.push(PathBuf::from(root));
        }
    }
    roots
}

fn open_key(
    hive: RegistryHive,
    key_path: &str,
    access: windows::Win32::System::Registry::REG_SAM_FLAGS,
) -> Result<Option<HKEY>, RegistryAccessError> {
    let hive = match hive {
        RegistryHive::CurrentUser => HKEY_CURRENT_USER,
        RegistryHive::LocalMachine => HKEY_LOCAL_MACHINE,
    };
    let path = wide_string(key_path);
    let mut key = HKEY::default();
    let status = unsafe { RegOpenKeyExW(hive, PCWSTR(path.as_ptr()), None, access, &mut key) };
    match status {
        ERROR_SUCCESS => Ok(Some(key)),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_ACCESS_DENIED => Err(RegistryAccessError::AccessDenied),
        code => Err(RegistryAccessError::Unexpected { code: code.0 }),
    }
}

fn read_string_values(key: HKEY) -> Result<Option<Vec<(String, String)>>, RegistryAccessError> {
    let mut value_count = 0u32;
    let mut max_name_length = 0u32;
    let mut max_value_length = 0u32;
    let status = unsafe {
        RegQueryInfoKeyW(
            key,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut value_count),
            Some(&mut max_name_length),
            Some(&mut max_value_length),
            None,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(map_status(status));
    }
    let mut values = Vec::with_capacity(value_count as usize);
    for index in 0..value_count {
        let mut name = vec![0u16; max_name_length as usize + 1];
        let mut data = vec![0u8; max_value_length as usize + 2];
        let mut value_type = REG_VALUE_TYPE(0);
        loop {
            let mut name_length = name.len() as u32;
            let mut data_length = data.len() as u32;
            let status = unsafe {
                RegEnumValueW(
                    key,
                    index,
                    Some(PWSTR(name.as_mut_ptr())),
                    &mut name_length,
                    None,
                    Some(&mut value_type.0),
                    Some(data.as_mut_ptr()),
                    Some(&mut data_length),
                )
            };
            if status == ERROR_MORE_DATA {
                if name_length as usize >= name.len() {
                    name.resize(name_length as usize + 1, 0);
                }
                if data_length as usize > data.len() {
                    data.resize(data_length as usize, 0);
                }
                continue;
            }
            if status == ERROR_NO_MORE_ITEMS {
                return Ok(Some(values));
            }
            if status != ERROR_SUCCESS {
                return Err(map_status(status));
            }
            if value_type != REG_SZ && value_type != REG_EXPAND_SZ {
                break;
            }
            let name = string_from_utf16(&name, name_length)?;
            let value = string_from_utf16_bytes(&data, data_length)?;
            values.push((name, value));
            break;
        }
    }
    Ok(Some(values))
}

fn read_subkey_names(key: HKEY) -> Result<Option<Vec<String>>, RegistryAccessError> {
    let mut subkey_count = 0u32;
    let mut max_subkey_length = 0u32;
    let status = unsafe {
        RegQueryInfoKeyW(
            key,
            None,
            None,
            None,
            Some(&mut subkey_count),
            Some(&mut max_subkey_length),
            None,
            None,
            None,
            None,
            None,
            None,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(map_status(status));
    }
    let mut names = Vec::with_capacity(subkey_count as usize);
    for index in 0..subkey_count {
        let mut name = vec![0u16; max_subkey_length as usize + 1];
        let mut name_length = name.len() as u32;
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_length,
                None,
                None,
                None,
                None,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            return Ok(Some(names));
        }
        if status != ERROR_SUCCESS {
            return Err(map_status(status));
        }
        names.push(string_from_utf16(&name, name_length)?);
    }
    Ok(Some(names))
}

fn string_from_utf16(buffer: &[u16], length: u32) -> Result<String, RegistryAccessError> {
    let units = &buffer[..length as usize];
    String::from_utf16(units).map_err(|_| RegistryAccessError::InvalidData)
}

fn string_from_utf16_bytes(buffer: &[u8], length: u32) -> Result<String, RegistryAccessError> {
    let bytes = &buffer[..length as usize];
    if bytes.len() % 2 != 0 {
        return Err(RegistryAccessError::InvalidData);
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    String::from_utf16(&units).map_err(|_| RegistryAccessError::InvalidData)
}

fn map_status(status: windows::Win32::Foundation::WIN32_ERROR) -> RegistryAccessError {
    match status {
        ERROR_ACCESS_DENIED => RegistryAccessError::AccessDenied,
        code => RegistryAccessError::Unexpected { code: code.0 },
    }
}

fn wide_string(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}
