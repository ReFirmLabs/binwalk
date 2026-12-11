use crate::extractors::obmd::{is_compressed, parse_obmd_container};
use crate::signatures::common::{CONFIDENCE_HIGH, SignatureError, SignatureResult};

/// Human readable description
pub const DESCRIPTION: &str = "OpenBoot OBMD dropin container";

/// OBMD entry magic bytes
pub fn obmd_magic() -> Vec<Vec<u8>> {
    vec![b"OBMD".to_vec()]
}

/// Validates an OBMD dropin container; each entry's header and checksum must be valid
pub fn obmd_parser(file_data: &[u8], offset: usize) -> Result<SignatureResult, SignatureError> {
    let mut result = SignatureResult {
        offset,
        description: DESCRIPTION.to_string(),
        confidence: CONFIDENCE_HIGH,
        ..Default::default()
    };

    if let Ok(container) = parse_obmd_container(file_data, offset) {
        let compressed_count = container
            .entries
            .iter()
            .filter(|entry| {
                is_compressed(&file_data[offset + entry.data_start()..offset + entry.data_end()])
            })
            .count();

        let names: Vec<String> = container
            .entries
            .iter()
            .map(|entry| format!("'{}'", entry.header.name))
            .collect();

        result.size = container.size;
        result.description = format!(
            "{}, {} entries ({} compressed): {}, total size: {} bytes",
            result.description,
            container.entries.len(),
            compressed_count,
            names.join(" "),
            result.size
        );

        return Ok(result);
    }

    Err(SignatureError)
}
