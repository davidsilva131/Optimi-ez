use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistryHive {
    CurrentUser,
    LocalMachine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistryValueType {
    Dword,
    Qword,
    Sz,
    ExpandSz,
    MultiSz,
    Binary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryData {
    pub value_type: RegistryValueType,
    pub bytes: Vec<u8>,
}

impl RegistryData {
    pub fn dword(value: u32) -> Self {
        Self {
            value_type: RegistryValueType::Dword,
            bytes: value.to_le_bytes().to_vec(),
        }
    }

    pub fn qword(value: u64) -> Self {
        Self {
            value_type: RegistryValueType::Qword,
            bytes: value.to_le_bytes().to_vec(),
        }
    }

    pub fn string(value: &str) -> Self {
        Self {
            value_type: RegistryValueType::Sz,
            bytes: utf16_bytes(value, true),
        }
    }

    pub fn expand_string(value: &str) -> Self {
        Self {
            value_type: RegistryValueType::ExpandSz,
            bytes: utf16_bytes(value, true),
        }
    }

    pub fn multi_string(values: &[&str]) -> Self {
        let mut bytes = Vec::new();
        for value in values {
            bytes.extend(utf16_bytes(value, true));
        }
        bytes.extend(0u16.to_le_bytes());
        Self {
            value_type: RegistryValueType::MultiSz,
            bytes,
        }
    }

    pub fn binary(bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            value_type: RegistryValueType::Binary,
            bytes: bytes.into(),
        }
    }
}

fn utf16_bytes(value: &str, terminated: bool) -> Vec<u8> {
    let units = value
        .encode_utf16()
        .chain(terminated.then_some(0))
        .collect::<Vec<u16>>();
    units
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect::<Vec<u8>>()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RegistrySnapshot {
    Absent,
    Present { value: RegistryData },
}

impl RegistrySnapshot {
    pub fn present(value: RegistryData) -> Self {
        Self::Present { value }
    }

    pub fn value(&self) -> Option<&RegistryData> {
        match self {
            Self::Absent => None,
            Self::Present { value } => Some(value),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegistrySettingDefinition {
    pub hive: RegistryHive,
    pub key_path: &'static str,
    pub value_name: &'static str,
    pub value_type: RegistryValueType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RegistrySettingId {
    GameDvrHistoricalCapture,
    ProvisionalDwordFixture,
}

impl RegistrySettingId {
    pub const ALL: [Self; 2] = [
        Self::GameDvrHistoricalCapture,
        Self::ProvisionalDwordFixture,
    ];

    pub const CATALOG: [Self; 1] = [Self::GameDvrHistoricalCapture];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GameDvrHistoricalCapture => "game-dvr-historical-capture",
            Self::ProvisionalDwordFixture => "provisional-dword-fixture",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|setting| setting.as_str() == value)
    }

    pub const fn definition(self) -> RegistrySettingDefinition {
        match self {
            Self::GameDvrHistoricalCapture => RegistrySettingDefinition {
                hive: RegistryHive::CurrentUser,
                key_path: r"Software\Microsoft\Windows\CurrentVersion\GameDVR",
                value_name: "HistoricalCaptureEnabled",
                value_type: RegistryValueType::Dword,
            },
            Self::ProvisionalDwordFixture => RegistrySettingDefinition {
                hive: RegistryHive::CurrentUser,
                key_path: r"Software\Optimi-ez\SettingsFixture",
                value_name: "ProvisionalValue",
                value_type: RegistryValueType::Dword,
            },
        }
    }
}

impl std::fmt::Display for RegistrySettingId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_data_round_trips_utf16_with_a_terminator() {
        let data = RegistryData::string("Game DVR");

        assert_eq!(data.value_type, RegistryValueType::Sz);
        assert_eq!(
            data.bytes,
            "Game DVR"
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
        );
    }

    #[test]
    fn an_unknown_setting_id_is_rejected() {
        assert!(serde_json::from_str::<RegistrySettingId>("\"unknown-setting\"").is_err());
    }

    #[test]
    fn every_setting_id_round_trips_through_its_name() {
        for setting in RegistrySettingId::ALL {
            let encoded = serde_json::to_string(&setting).expect("setting id serializes");
            assert_eq!(encoded, format!("\"{}\"", setting.as_str()));
            assert_eq!(
                serde_json::from_str::<RegistrySettingId>(&encoded).expect("setting id parses"),
                setting
            );
        }
    }

    #[test]
    fn the_provisional_setting_uses_a_dword_definition() {
        let definition = RegistrySettingId::ProvisionalDwordFixture.definition();

        assert_eq!(definition.hive, RegistryHive::CurrentUser);
        assert_eq!(definition.value_type, RegistryValueType::Dword);
        assert!(definition.key_path.starts_with("Software\\Optimi-ez\\"));
    }
}
