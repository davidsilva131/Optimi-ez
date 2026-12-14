use std::io;
use std::path::{Path, PathBuf};

use optimi_domain::catalog::Catalog;
use optimi_domain::discovery::{
    MANUAL_IDENTITY_RULES, ManualExecutableEvidence, ManualIdentityRule, ManualSelectionFailure,
    ManualSelectionResult, resolve_manual_entry,
};
use sha2::{Digest, Sha256};

use super::{WindowsEnvironment, io_reason};

const MZ_MAGIC: [u8; 2] = *b"MZ";
const PE_SIGNATURE: [u8; 4] = *b"PE\0\0";
const PE_OFFSET_LOCATION: usize = 0x3c;
const COFF_HEADER_SIZE: usize = 20;
const COFF_NUMBER_OF_SECTIONS_OFFSET: usize = 2;
const COFF_SIZE_OF_OPTIONAL_HEADER_OFFSET: usize = 16;
const OPTIONAL_HEADER_MAGIC_PE32: u16 = 0x010b;
const OPTIONAL_HEADER_MAGIC_PE32_PLUS: u16 = 0x020b;
const PE32_OPTIONAL_HEADER_MIN_SIZE: usize = 96;
const PE32_PLUS_OPTIONAL_HEADER_MIN_SIZE: usize = 112;
const NUMBER_OF_RVA_AND_SIZES_SIZE: usize = 4;
const DATA_DIRECTORY_SIZE: usize = 8;
const MAX_DATA_DIRECTORIES: usize = 16;
const MAX_SECTIONS: usize = 96;
const SECTION_HEADER_SIZE: usize = 40;
const SECTION_RAW_SIZE_OFFSET: usize = 16;
const SECTION_RAW_POINTER_OFFSET: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickedExecutable {
    Selected(PathBuf),
    Cancelled,
    PickerFailed { code: u32 },
}

pub trait ManualEnvironment {
    fn pick_executable(&self) -> PickedExecutable;
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
}

impl ManualEnvironment for WindowsEnvironment {
    fn pick_executable(&self) -> PickedExecutable {
        pick_executable_file()
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }
}

pub fn pick_game_executable() -> ManualSelectionResult {
    pick(
        &WindowsEnvironment,
        &Catalog::embedded(),
        MANUAL_IDENTITY_RULES,
    )
}

pub fn pick(
    environment: &dyn ManualEnvironment,
    catalog: &Catalog,
    rules: &[ManualIdentityRule],
) -> ManualSelectionResult {
    match environment.pick_executable() {
        PickedExecutable::Cancelled => ManualSelectionResult::Cancelled,
        PickedExecutable::PickerFailed { code } => ManualSelectionResult::PickerFailed { code },
        PickedExecutable::Selected(path) => resolve_selected(environment, &path, catalog, rules),
    }
}

pub fn resolve_selected(
    environment: &dyn ManualEnvironment,
    path: &Path,
    catalog: &Catalog,
    rules: &[ManualIdentityRule],
) -> ManualSelectionResult {
    if !has_executable_extension(path) {
        return ManualSelectionResult::Failed {
            path: path.to_path_buf(),
            failure: ManualSelectionFailure::NotExecutable,
        };
    }
    let bytes = match environment.read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            return ManualSelectionResult::Failed {
                path: path.to_path_buf(),
                failure: ManualSelectionFailure::Inaccessible {
                    reason: io_reason(&error),
                },
            };
        }
    };
    let Some(evidence) = portable_executable_evidence(&bytes) else {
        return ManualSelectionResult::Failed {
            path: path.to_path_buf(),
            failure: ManualSelectionFailure::Malformed,
        };
    };
    ManualSelectionResult::Resolved {
        entry: resolve_manual_entry(path.to_path_buf(), &evidence, rules, catalog),
    }
}

fn has_executable_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

fn portable_executable_evidence(bytes: &[u8]) -> Option<ManualExecutableEvidence> {
    if !is_portable_executable(bytes) {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut sha256 = String::with_capacity(digest.len() * 2);
    for byte in digest {
        sha256.push_str(&format!("{byte:02x}"));
    }
    Some(ManualExecutableEvidence::PortableExecutable { sha256 })
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let slice = bytes.get(offset..end)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn is_portable_executable(bytes: &[u8]) -> bool {
    if bytes.len() < PE_OFFSET_LOCATION + 4 || bytes[..2] != MZ_MAGIC {
        return false;
    }
    let Some(pe_offset) = read_u32(bytes, PE_OFFSET_LOCATION).map(|value| value as usize) else {
        return false;
    };
    let Some(pe_signature_end) = pe_offset.checked_add(PE_SIGNATURE.len()) else {
        return false;
    };
    if bytes.get(pe_offset..pe_signature_end) != Some(PE_SIGNATURE.as_slice()) {
        return false;
    }
    let Some(coff_end) = pe_signature_end.checked_add(COFF_HEADER_SIZE) else {
        return false;
    };
    if coff_end > bytes.len() {
        return false;
    }
    let Some(number_of_sections_offset) =
        pe_signature_end.checked_add(COFF_NUMBER_OF_SECTIONS_OFFSET)
    else {
        return false;
    };
    let Some(number_of_sections) =
        read_u16(bytes, number_of_sections_offset).map(|value| value as usize)
    else {
        return false;
    };
    if number_of_sections > MAX_SECTIONS {
        return false;
    }
    let Some(optional_size_offset) =
        pe_signature_end.checked_add(COFF_SIZE_OF_OPTIONAL_HEADER_OFFSET)
    else {
        return false;
    };
    let Some(optional_size) = read_u16(bytes, optional_size_offset).map(|value| value as usize)
    else {
        return false;
    };
    let optional_start = coff_end;
    let Some(optional_end) = optional_start.checked_add(optional_size) else {
        return false;
    };
    if optional_end > bytes.len() {
        return false;
    }
    let Some(magic) = read_u16(bytes, optional_start) else {
        return false;
    };
    let minimum_optional_size = match magic {
        OPTIONAL_HEADER_MAGIC_PE32 => PE32_OPTIONAL_HEADER_MIN_SIZE,
        OPTIONAL_HEADER_MAGIC_PE32_PLUS => PE32_PLUS_OPTIONAL_HEADER_MIN_SIZE,
        _ => return false,
    };
    if optional_size < minimum_optional_size {
        return false;
    }
    let Some(rva_count_offset) = optional_start
        .checked_add(minimum_optional_size)
        .and_then(|end| end.checked_sub(NUMBER_OF_RVA_AND_SIZES_SIZE))
    else {
        return false;
    };
    let Some(rva_count) = read_u32(bytes, rva_count_offset).map(|value| value as usize) else {
        return false;
    };
    if rva_count > MAX_DATA_DIRECTORIES {
        return false;
    }
    let Some(data_directories_end) = rva_count
        .checked_mul(DATA_DIRECTORY_SIZE)
        .and_then(|size| minimum_optional_size.checked_add(size))
    else {
        return false;
    };
    if data_directories_end > optional_size {
        return false;
    }
    let Some(section_table_size) = number_of_sections.checked_mul(SECTION_HEADER_SIZE) else {
        return false;
    };
    let Some(section_table_end) = optional_end.checked_add(section_table_size) else {
        return false;
    };
    if section_table_end > bytes.len() {
        return false;
    }
    for index in 0..number_of_sections {
        let Some(section_offset) = index
            .checked_mul(SECTION_HEADER_SIZE)
            .and_then(|offset| optional_end.checked_add(offset))
        else {
            return false;
        };
        let Some(raw_size_offset) = section_offset.checked_add(SECTION_RAW_SIZE_OFFSET) else {
            return false;
        };
        let Some(raw_pointer_offset) = section_offset.checked_add(SECTION_RAW_POINTER_OFFSET)
        else {
            return false;
        };
        let Some(raw_size) = read_u32(bytes, raw_size_offset).map(|value| value as usize) else {
            return false;
        };
        let Some(raw_pointer) = read_u32(bytes, raw_pointer_offset).map(|value| value as usize)
        else {
            return false;
        };
        if raw_size > 0 {
            let Some(raw_end) = raw_pointer.checked_add(raw_size) else {
                return false;
            };
            if raw_end > bytes.len() {
                return false;
            }
        }
    }
    true
}

#[cfg(windows)]
fn pick_executable_file() -> PickedExecutable {
    use windows::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
        OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    use windows::core::{PCWSTR, PWSTR};

    const BUFFER_LEN: usize = 32 * 1024;
    const FILTER: &str = "Executable files (*.exe)\0*.exe\0\0";
    const TITLE: &str = "Select a game executable";

    let filter: Vec<u16> = FILTER.encode_utf16().collect();
    let title: Vec<u16> = TITLE.encode_utf16().chain(std::iter::once(0)).collect();
    let mut buffer = vec![0u16; BUFFER_LEN];
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_DONTADDTORECENT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let selected = unsafe { GetOpenFileNameW(&mut dialog).as_bool() };
    if !selected {
        let error = unsafe { CommDlgExtendedError() };
        return if error.0 == 0 {
            PickedExecutable::Cancelled
        } else {
            PickedExecutable::PickerFailed { code: error.0 }
        };
    }
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    if length == 0 {
        return PickedExecutable::Cancelled;
    }
    let path = String::from_utf16_lossy(&buffer[..length]);
    if path.is_empty() {
        PickedExecutable::Cancelled
    } else {
        PickedExecutable::Selected(PathBuf::from(path))
    }
}

#[cfg(not(windows))]
fn pick_executable_file() -> PickedExecutable {
    PickedExecutable::Cancelled
}
