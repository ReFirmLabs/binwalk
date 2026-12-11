use crate::extractors::sunlzw::{SUNLZW_HEADER_SIZE, SUNLZW_MAGIC};
use crate::structures::common::{self, StructureError};

/// Struct to store Sun COMP header info
#[derive(Debug, Default, Clone)]
pub struct SunCompHeader {
    /// Size of the COMP header; the Sun LZW stream immediately follows
    pub header_size: usize,
    /// Size of the compressed data, including the COMP header
    pub compressed_size: usize,
    /// Size of the decompressed data
    pub decompressed_size: usize,
}

/// Parses the 16-byte header that precedes Sun LZW compressed data in OpenBoot images:
/// 'COMP' + compressed size (including this header), 'COMP' + decompressed size; all big endian.
pub fn parse_sun_comp_header(comp_data: &[u8]) -> Result<SunCompHeader, StructureError> {
    const COMP_MAGIC: usize = 0x434F4D50;

    let comp_structure = vec![
        ("magic1", "u32"),
        ("compressed_size", "u32"),
        ("magic2", "u32"),
        ("decompressed_size", "u32"),
    ];

    let header_size = common::size(&comp_structure);

    let comp_header = common::parse(comp_data, &comp_structure, "big")?;

    if comp_header["magic1"] == COMP_MAGIC
        && comp_header["magic2"] == COMP_MAGIC
        && comp_header["compressed_size"] > (header_size + SUNLZW_HEADER_SIZE)
        && comp_header["decompressed_size"] > 0
        && let Some(lzw_magic) = comp_data.get(header_size..header_size + SUNLZW_MAGIC.len())
        && lzw_magic == SUNLZW_MAGIC
    {
        return Ok(SunCompHeader {
            header_size,
            compressed_size: comp_header["compressed_size"],
            decompressed_size: comp_header["decompressed_size"],
        });
    }

    Err(StructureError)
}
