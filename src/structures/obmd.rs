use crate::structures::common::{self, StructureError};

/// OBMD entry magic bytes
pub const OBMD_MAGIC: &[u8] = b"OBMD";

/// Size of an OBMD entry header
pub const OBMD_HEADER_SIZE: usize = 32;

/// Offset of the checksum field in the OBMD entry header
const CHECKSUM_OFFSET: usize = 8;

/// Offset of the entry name in the OBMD entry header
const NAME_OFFSET: usize = 16;

/// Struct to store OBMD entry header info
#[derive(Debug, Default, Clone)]
pub struct OBMDEntryHeader {
    /// Size of the entry header; the entry data immediately follows
    pub header_size: usize,
    /// Size of the entry data, not including the header
    pub data_size: usize,
    /// 16-bit checksum of the entry header and data
    pub checksum: usize,
    /// Entry name
    pub name: String,
}

/// Parses an OpenBoot "dropin" (OBMD) entry header.
///
/// All fields are big endian:
///
/// | Offset | Size | Description                                       |
/// |--------|------|---------------------------------------------------|
/// | 0      | 4    | Magic, 'OBMD'                                     |
/// | 4      | 4    | Size of the entry data, not including the header  |
/// | 8      | 4    | Checksum; only the low 16 bits are used           |
/// | 12     | 4    | Unknown; zero in all observed samples             |
/// | 16     | 16   | Entry name, NUL padded                            |
///
/// The checksum is not validated here, as that requires the entry data; see `obmd_checksum`.
pub fn parse_obmd_entry_header(obmd_data: &[u8]) -> Result<OBMDEntryHeader, StructureError> {
    const MAX_CHECKSUM: usize = 0xFFFF;
    const MAGIC: usize = 0x4F424D44;

    let obmd_structure = vec![
        ("magic", "u32"),
        ("data_size", "u32"),
        ("checksum", "u32"),
        ("unknown", "u32"),
    ];

    let obmd_header = common::parse(obmd_data, &obmd_structure, "big")?;

    if obmd_header["magic"] != MAGIC
        || obmd_header["data_size"] == 0
        || obmd_header["checksum"] > MAX_CHECKSUM
    {
        return Err(StructureError);
    }

    let name_bytes = obmd_data
        .get(NAME_OFFSET..OBMD_HEADER_SIZE)
        .ok_or(StructureError)?;

    // Name must be printable, non-empty, and padded with NULL bytes
    let name_length = name_bytes
        .iter()
        .position(|b| *b == 0)
        .unwrap_or(name_bytes.len());

    if name_length == 0
        || !name_bytes[..name_length].iter().all(u8::is_ascii_graphic)
        || !name_bytes[name_length..].iter().all(|b| *b == 0)
    {
        return Err(StructureError);
    }

    Ok(OBMDEntryHeader {
        header_size: OBMD_HEADER_SIZE,
        data_size: obmd_header["data_size"],
        checksum: obmd_header["checksum"],
        name: String::from_utf8_lossy(&name_bytes[..name_length]).to_string(),
    })
}

/// Calculates the checksum of an OBMD entry (header + data).
///
/// This is the one's complement of the one's complement sum of all big endian 16-bit words in the entry,
/// with the checksum field treated as zero. The words are summed in a 32-bit accumulator that silently
/// wraps around before the carries are folded, which matters for entries larger than about 128KB.
pub fn obmd_checksum(entry_data: &[u8]) -> usize {
    let mut sum: u32 = 0;

    for (i, word) in entry_data.chunks(2).enumerate() {
        let i = i * 2;

        if (CHECKSUM_OFFSET..CHECKSUM_OFFSET + 4).contains(&i) {
            continue;
        }

        let value = match word {
            [hi, lo] => u16::from_be_bytes([*hi, *lo]),
            [hi] => u16::from_be_bytes([*hi, 0]),
            _ => 0,
        };

        sum = sum.wrapping_add(value as u32);
    }

    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }

    (!sum & 0xFFFF) as usize
}
