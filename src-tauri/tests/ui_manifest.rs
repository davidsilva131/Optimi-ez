#![cfg(windows)]

use std::fs;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

const RT_MANIFEST: u32 = 24;

struct Section {
    virtual_address: u32,
    virtual_size: u32,
    raw_size: u32,
    raw_pointer: u32,
}

struct ManifestResource {
    resource_id: Option<u32>,
    language_id: Option<u32>,
    bytes: Vec<u8>,
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn rva_to_offset(sections: &[Section], rva: u32) -> Option<usize> {
    for section in sections {
        let span = section.virtual_size.max(section.raw_size);
        let end = section.virtual_address.checked_add(span)?;
        if rva < section.virtual_address || rva >= end {
            continue;
        }
        let delta = rva - section.virtual_address;
        if delta >= section.raw_size {
            return None;
        }
        return section
            .raw_pointer
            .checked_add(delta)
            .map(|value| value as usize);
    }
    None
}

struct ManifestScanner<'a> {
    executable: &'a [u8],
    sections: &'a [Section],
    resource_base: usize,
    resources: Vec<ManifestResource>,
}

impl ManifestScanner<'_> {
    fn collect_manifests(
        &mut self,
        directory_offset: usize,
        depth: usize,
        type_id: Option<u32>,
        resource_id: Option<u32>,
    ) {
        let directory = self.resource_base + directory_offset;
        let named = read_u16(self.executable, directory + 12)
            .expect("resource directory has a named entry count") as usize;
        let ids = read_u16(self.executable, directory + 14)
            .expect("resource directory has an id entry count") as usize;
        for index in 0..named + ids {
            let entry = directory + 16 + index * 8;
            let name_or_id =
                read_u32(self.executable, entry).expect("resource entry has a name or id");
            let offset =
                read_u32(self.executable, entry + 4).expect("resource entry has an offset");
            let entry_id = (name_or_id & 0x8000_0000 == 0).then_some(name_or_id);
            let is_directory = offset & 0x8000_0000 != 0;
            let target = (offset & 0x7fff_ffff) as usize;
            if is_directory {
                let next_type = if depth == 0 { entry_id } else { type_id };
                if depth == 0 && next_type != Some(RT_MANIFEST) {
                    continue;
                }
                let next_resource = if depth == 1 { entry_id } else { resource_id };
                self.collect_manifests(target, depth + 1, next_type, next_resource);
                continue;
            }
            if depth != 2 || type_id != Some(RT_MANIFEST) {
                continue;
            }
            let data_entry = self.resource_base + target;
            let data_rva =
                read_u32(self.executable, data_entry).expect("resource data entry has an rva");
            let data_size = read_u32(self.executable, data_entry + 4)
                .expect("resource data entry has a size") as usize;
            let data_offset =
                rva_to_offset(self.sections, data_rva).expect("manifest rva maps to a section");
            self.resources.push(ManifestResource {
                resource_id,
                language_id: entry_id,
                bytes: self.executable[data_offset..data_offset + data_size].to_vec(),
            });
        }
    }
}

fn embedded_manifests(executable: &[u8]) -> Vec<ManifestResource> {
    assert!(
        executable.len() > 0x40,
        "executable is too small to be a PE image"
    );
    assert_eq!(
        &executable[..2],
        b"MZ",
        "executable is missing the DOS header"
    );
    let pe_offset = read_u32(executable, 0x3C).expect("DOS header has a PE offset") as usize;
    assert_eq!(
        &executable[pe_offset..pe_offset + 4],
        b"PE\0\0",
        "executable is missing the PE signature"
    );
    let coff = pe_offset + 4;
    let section_count =
        read_u16(executable, coff + 2).expect("COFF header has a section count") as usize;
    let optional_size =
        read_u16(executable, coff + 16).expect("COFF header has an optional size") as usize;
    let optional = coff + 20;
    let magic = read_u16(executable, optional).expect("optional header has a magic value");
    let data_directories = match magic {
        0x10b => optional + 96,
        0x20b => optional + 112,
        other => panic!("unsupported PE optional header magic {other:#x}"),
    };
    let resource_directory_entry = data_directories + 2 * 8;
    let resource_rva =
        read_u32(executable, resource_directory_entry).expect("data directory has a resource rva");
    let resource_size = read_u32(executable, resource_directory_entry + 4)
        .expect("data directory has a resource size");
    assert!(
        resource_rva != 0 && resource_size != 0,
        "executable has no resource directory"
    );
    let section_table = optional + optional_size;
    let mut sections = Vec::with_capacity(section_count);
    for index in 0..section_count {
        let header = section_table + index * 40;
        sections.push(Section {
            virtual_size: read_u32(executable, header + 8)
                .expect("section header has a virtual size"),
            virtual_address: read_u32(executable, header + 12)
                .expect("section header has a virtual address"),
            raw_size: read_u32(executable, header + 16).expect("section header has a raw size"),
            raw_pointer: read_u32(executable, header + 20)
                .expect("section header has a raw pointer"),
        });
    }
    let resource_base =
        rva_to_offset(&sections, resource_rva).expect("resource directory rva maps to a section");
    let mut scanner = ManifestScanner {
        executable,
        sections: &sections,
        resource_base,
        resources: Vec::new(),
    };
    scanner.collect_manifests(0, 0, None, None);
    scanner.resources
}

#[derive(Debug, PartialEq, Eq)]
struct ExecutionLevel {
    level: String,
    ui_access: String,
}

struct ManifestSummary {
    saw_trust_info: bool,
    execution_levels: Vec<ExecutionLevel>,
    common_controls_v6: bool,
}

fn attribute(reader: &Reader<&[u8]>, element: &BytesStart<'_>, key: &[u8]) -> Option<String> {
    for attribute in element.attributes() {
        let attribute = attribute.expect("manifest attribute is well formed");
        if attribute.key.as_ref() == key {
            return Some(
                attribute
                    .decode_and_unescape_value(reader.decoder())
                    .expect("manifest attribute is readable")
                    .into_owned(),
            );
        }
    }
    None
}

fn path_is(stack: &[String], expected: &[&str]) -> bool {
    stack
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .ends_with(expected)
}

fn handle_element(
    reader: &Reader<&[u8]>,
    element: &BytesStart<'_>,
    stack: &mut Vec<String>,
    summary: &mut ManifestSummary,
    is_empty: bool,
) {
    let local = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
    if local == "trustInfo" {
        summary.saw_trust_info = true;
    }
    if local == "requestedExecutionLevel" {
        assert!(
            path_is(
                stack,
                &["assembly", "trustInfo", "security", "requestedPrivileges"]
            ),
            "requestedExecutionLevel must appear under trustInfo/security/requestedPrivileges"
        );
        summary.execution_levels.push(ExecutionLevel {
            level: attribute(reader, element, b"level")
                .expect("requestedExecutionLevel declares a level"),
            ui_access: attribute(reader, element, b"uiAccess")
                .expect("requestedExecutionLevel declares uiAccess"),
        });
    }
    if local == "assemblyIdentity"
        && path_is(stack, &["assembly", "dependency", "dependentAssembly"])
        && attribute(reader, element, b"name").as_deref()
            == Some("Microsoft.Windows.Common-Controls")
    {
        summary.common_controls_v6 = attribute(reader, element, b"type").as_deref()
            == Some("win32")
            && attribute(reader, element, b"version").as_deref() == Some("6.0.0.0")
            && attribute(reader, element, b"processorArchitecture").as_deref() == Some("*")
            && attribute(reader, element, b"publicKeyToken").as_deref() == Some("6595b64144ccf1df")
            && attribute(reader, element, b"language").as_deref() == Some("*");
    }
    if !is_empty {
        stack.push(local);
    }
}

fn parse_manifest(bytes: &[u8]) -> ManifestSummary {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut buffer = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut summary = ManifestSummary {
        saw_trust_info: false,
        execution_levels: Vec::new(),
        common_controls_v6: false,
    };
    loop {
        let event = reader
            .read_event_into(&mut buffer)
            .unwrap_or_else(|error| panic!("manifest is not valid XML: {error}"));
        match &event {
            Event::Start(element) => {
                handle_element(&reader, element, &mut stack, &mut summary, false);
            }
            Event::Empty(element) => {
                handle_element(&reader, element, &mut stack, &mut summary, true);
            }
            Event::End(element) => {
                let local = String::from_utf8_lossy(element.local_name().as_ref()).into_owned();
                let popped = stack.pop();
                assert_eq!(popped.as_deref(), Some(local.as_str()));
            }
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    assert!(
        stack.is_empty(),
        "manifest has unclosed elements: {stack:?}"
    );
    summary
}

#[test]
fn release_ui_executable_embeds_as_invoker_manifest_with_common_controls_v6() {
    let executable_path = env!("CARGO_BIN_EXE_optimi-ez");
    let executable = fs::read(executable_path).expect("the UI executable is readable");
    let manifests = embedded_manifests(&executable);
    assert_eq!(
        manifests.len(),
        1,
        "expected one RT_MANIFEST resource, found {}",
        manifests.len()
    );
    let manifest = &manifests[0];
    assert_eq!(
        manifest.resource_id,
        Some(1),
        "the effective process manifest must use resource id 1"
    );
    assert!(manifest.language_id.is_some());
    let text = String::from_utf8(manifest.bytes.clone()).expect("manifest is UTF-8");
    assert!(!text.contains("requireAdministrator"));
    assert!(!text.contains("highestAvailable"));
    let summary = parse_manifest(&manifest.bytes);
    assert!(summary.saw_trust_info, "manifest must declare trustInfo");
    assert_eq!(
        summary.execution_levels,
        vec![ExecutionLevel {
            level: "asInvoker".to_owned(),
            ui_access: "false".to_owned(),
        }]
    );
    assert!(
        summary.common_controls_v6,
        "manifest must keep the Microsoft.Windows.Common-Controls 6.0.0.0 dependency"
    );
    println!("ui manifest executable={executable_path}");
    println!(
        "ui manifest count={} resource_id={:?} language_id={:?}",
        manifests.len(),
        manifest.resource_id,
        manifest.language_id
    );
    println!(
        "ui manifest trust_info={} execution_levels={:?} common_controls_v6={}",
        summary.saw_trust_info, summary.execution_levels, summary.common_controls_v6
    );
}
