use crate::signatures::common::{CONFIDENCE_HIGH, SignatureError, SignatureResult};
use crate::structures::fcode::{fcode_checksums, parse_fcode_header};

/// Human readable description
pub const DESCRIPTION: &str = "IEEE 1275 FCode image";

/// FCode start token followed by a format byte; these are short, so only matched at the start of a file
pub fn fcode_magic() -> Vec<Vec<u8>> {
    let mut magics = Vec::new();

    for start_token in [0xF0, 0xF1, 0xF2, 0xF3] {
        for format in [0x03, 0x08] {
            magics.push(vec![start_token, format]);
        }
    }

    magics
}

/// Validates an FCode header, including its checksum
pub fn fcode_parser(file_data: &[u8], offset: usize) -> Result<SignatureResult, SignatureError> {
    // Tokens that end an FCode program: end0, end1
    const END_TOKENS: &[u8] = &[0x00, 0xFF];

    let mut result = SignatureResult {
        offset,
        description: DESCRIPTION.to_string(),
        confidence: CONFIDENCE_HIGH,
        ..Default::default()
    };

    if let Some(fcode_data) = file_data.get(offset..)
        && let Ok(fcode_header) = parse_fcode_header(fcode_data)
        && let Some(fcode_body) = fcode_data.get(fcode_header.header_size..fcode_header.total_size)
        && let Some(last_token) = fcode_body.last()
        && END_TOKENS.contains(last_token)
    {
        let (plain_sum, folded_sum) = fcode_checksums(fcode_body);

        let checksum_type = if fcode_header.checksum == folded_sum {
            "one's complement"
        } else if fcode_header.checksum == plain_sum {
            "plain"
        } else {
            return Err(SignatureError);
        };

        result.size = fcode_header.total_size;
        result.description = format!(
            "{}, start token: {}, format: {:#04X}, {} checksum: {:#06X}, total size: {} bytes",
            result.description,
            fcode_header.start_token,
            fcode_header.format,
            checksum_type,
            fcode_header.checksum,
            result.size
        );

        return Ok(result);
    }

    Err(SignatureError)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds an FCode image around the given body, using the specified checksum function
    fn fcode_image(start_token: u8, body: &[u8], folded: bool) -> Vec<u8> {
        let (plain, one_complement) = fcode_checksums(body);
        let checksum = if folded { one_complement } else { plain };
        let mut image = vec![start_token, 0x08];
        image.extend_from_slice(&(checksum as u16).to_be_bytes());
        image.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
        image.extend_from_slice(body);
        image
    }

    #[test]
    fn checksums() {
        assert_eq!(fcode_checksums(&[0x01, 0x02]), (3, 3));
        // 0x102 bytes of 0xFF: sum = 0x100FE; plain = 0x00FE, folded = 0x00FF
        assert_eq!(fcode_checksums(&[0xFF; 0x102]), (0x00FE, 0x00FF));
    }

    #[test]
    fn parse_fcode() {
        // Large body so that the plain and one's complement checksums differ
        let mut body = vec![0xB7; 1000];
        body.push(0x00);
        assert_ne!(fcode_checksums(&body).0, fcode_checksums(&body).1);

        for folded in [true, false] {
            let mut image = fcode_image(0xF1, &body, folded);
            let size = image.len();
            image.extend_from_slice(b"trailing data");

            let result = fcode_parser(&image, 0).unwrap();
            assert_eq!(result.size, size);
            assert!(result.description.contains("start1"));
        }
    }

    #[test]
    fn parse_fcode_rejects_bad_images() {
        let body = b"\x10\x20\x30\x00";
        let image = fcode_image(0xF0, body, true);
        assert!(fcode_parser(&image, 0).is_ok());

        // Bad checksum
        let mut bad = image.clone();
        bad[3] ^= 1;
        assert!(fcode_parser(&bad, 0).is_err());

        // Unknown start token, unknown format
        for (index, value) in [(0, 0xF4), (1, 0x05)] {
            let mut bad = image.clone();
            bad[index] = value;
            assert!(fcode_parser(&bad, 0).is_err());
        }

        // Truncated
        assert!(fcode_parser(&image[..image.len() - 1], 0).is_err());

        // Does not end with an end token
        let image = fcode_image(0xF0, b"\x10\x20\x30\x40", true);
        assert!(fcode_parser(&image, 0).is_err());
    }
}
