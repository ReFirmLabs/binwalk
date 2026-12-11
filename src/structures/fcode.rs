use crate::structures::common::{self, StructureError};

/// Struct to store IEEE 1275 FCode header info
#[derive(Debug, Default, Clone)]
pub struct FCodeHeader {
    /// Size of the FCode header
    pub header_size: usize,
    /// Total size of the FCode program, including the header
    pub total_size: usize,
    /// Name of the start token (start0, start1, start2, start4)
    pub start_token: String,
    /// Format byte
    pub format: usize,
    /// Header checksum
    pub checksum: usize,
}

/// Parses an IEEE 1275 (Open Firmware) FCode program header:
/// start token (1 byte), format (1 byte), checksum (be16), total length including header (be32).
pub fn parse_fcode_header(fcode_data: &[u8]) -> Result<FCodeHeader, StructureError> {
    // Format bytes seen in the wild: 0x08 is used by IEEE 1275 FCode, 0x03 by some older Sun tokenizers
    const ALLOWED_FORMATS: &[usize] = &[0x03, 0x08];

    let fcode_structure = vec![
        ("start_token", "u8"),
        ("format", "u8"),
        ("checksum", "u16"),
        ("length", "u32"),
    ];

    let header_size = common::size(&fcode_structure);

    let fcode_header = common::parse(fcode_data, &fcode_structure, "big")?;

    let start_token = match fcode_header["start_token"] {
        0xF0 => "start0",
        0xF1 => "start1",
        0xF2 => "start2",
        0xF3 => "start4",
        _ => return Err(StructureError),
    };

    if ALLOWED_FORMATS.contains(&fcode_header["format"]) && fcode_header["length"] > header_size {
        return Ok(FCodeHeader {
            header_size,
            total_size: fcode_header["length"],
            start_token: start_token.to_string(),
            format: fcode_header["format"],
            checksum: fcode_header["checksum"],
        });
    }

    Err(StructureError)
}

/// Calculates an FCode checksum over the FCode body (the data following the header).
///
/// IEEE 1275 specifies a plain 16-bit sum of the body bytes, but Sun/Oracle tokenizers fold the carries
/// back into the sum (one's complement addition). Both are returned: (plain sum, one's complement sum).
/// They only differ for bodies whose byte sum exceeds 0xFFFF.
pub fn fcode_checksums(fcode_body: &[u8]) -> (usize, usize) {
    let sum: usize = fcode_body.iter().map(|b| *b as usize).sum();

    let mut folded = sum;
    while (folded >> 16) != 0 {
        folded = (folded & 0xFFFF) + (folded >> 16);
    }

    (sum & 0xFFFF, folded)
}
