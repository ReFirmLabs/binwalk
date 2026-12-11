use crate::extractors::sunlzw::sun_comp_decompress;
use crate::signatures::common::{CONFIDENCE_HIGH, SignatureError, SignatureResult};

/// Human readable description
pub const DESCRIPTION: &str = "Sun LZW compressed data";

/// COMP header magic bytes; Sun LZW data in OpenBoot images is preceded by a 'COMP' header
pub fn sun_comp_magic() -> Vec<Vec<u8>> {
    vec![b"COMP".to_vec()]
}

/// Validates a Sun COMP header and its Sun LZW compressed data
pub fn sun_comp_parser(file_data: &[u8], offset: usize) -> Result<SignatureResult, SignatureError> {
    let mut result = SignatureResult {
        offset,
        description: DESCRIPTION.to_string(),
        confidence: CONFIDENCE_HIGH,
        ..Default::default()
    };

    // Dry run decompression; this only succeeds if the data decompresses to exactly the declared size
    if let Some(comp_data) = file_data.get(offset..)
        && let Ok(comp_output) = sun_comp_decompress(comp_data)
    {
        result.size = comp_output.size;
        result.description = format!(
            "{}, compressed size: {} bytes, decompressed size: {} bytes",
            result.description,
            result.size,
            comp_output.data.len()
        );
        return Ok(result);
    }

    Err(SignatureError)
}
