use crate::extractors::common::{Chroot, ExtractionResult, Extractor, ExtractorType};
use crate::extractors::sunlzw::sun_comp_decompress;
use crate::structures::obmd::{
    OBMD_MAGIC, OBMDEntryHeader, obmd_checksum, parse_obmd_entry_header,
};
use std::collections::{HashMap, HashSet};

/// Entries are aligned to this many bytes
const OBMD_ALIGNMENT: usize = 4;

/// Magic bytes at the start of compressed entry data
const COMP_MAGIC: &[u8] = b"COMP";

/// Defines the internal extractor function for OpenBoot OBMD dropin containers
///
/// ```
/// use std::io::ErrorKind;
/// use std::process::Command;
/// use binwalk::extractors::common::ExtractorType;
/// use binwalk::extractors::obmd::obmd_extractor;
///
/// match obmd_extractor().utility {
///     ExtractorType::None => panic!("Invalid extractor type of None"),
///     ExtractorType::Internal(func) => println!("Internal extractor OK: {:?}", func),
///     ExtractorType::External(cmd) => {
///         if let Err(e) = Command::new(&cmd).output() {
///             if e.kind() == ErrorKind::NotFound {
///                 panic!("External extractor '{}' not found", cmd);
///             } else {
///                 panic!("Failed to execute external extractor '{}': {}", cmd, e);
///             }
///         }
///     }
/// }
/// ```
pub fn obmd_extractor() -> Extractor {
    Extractor {
        utility: ExtractorType::Internal(extract_obmd),
        ..Default::default()
    }
}

/// A validated OBMD entry
#[derive(Debug, Default, Clone)]
pub struct OBMDEntry {
    /// Offset of the entry header, relative to the start of the container
    pub offset: usize,
    /// The entry header
    pub header: OBMDEntryHeader,
}

impl OBMDEntry {
    /// Offset of the entry data, relative to the start of the container
    pub fn data_start(&self) -> usize {
        self.offset + self.header.header_size
    }

    /// Offset of the end of the entry data, relative to the start of the container
    pub fn data_end(&self) -> usize {
        self.data_start() + self.header.data_size
    }
}

/// A validated OBMD container
#[derive(Debug, Default, Clone)]
pub struct OBMDContainer {
    /// All entries, in order
    pub entries: Vec<OBMDEntry>,
    /// Size of the container, from the start of the first entry to the end of the last entry's data
    pub size: usize,
}

/// Error returned when no valid OBMD container is found
#[derive(Debug, Clone)]
pub struct OBMDError;

/// Parses and validates an OBMD entry at the start of `entry_data`, including its checksum
fn parse_obmd_entry(entry_data: &[u8]) -> Option<OBMDEntryHeader> {
    let header = parse_obmd_entry_header(entry_data).ok()?;
    let entry = entry_data.get(..header.header_size + header.data_size)?;

    if obmd_checksum(entry) == header.checksum {
        return Some(header);
    }

    None
}

/// Returns the offset of the next candidate entry after the entry data ending at `data_end`.
///
/// Entries start on 4-byte boundaries. Groups of entries may also be placed at fixed addresses in the
/// image, with the space in between filled with 0x00 (or 0xFF) bytes; this skips over that fill.
fn next_entry_offset(obmd_data: &[u8], data_end: usize) -> Option<usize> {
    const FILL_BYTES: &[u8] = b"\x00\xFF";

    let aligned_offset = data_end.next_multiple_of(OBMD_ALIGNMENT);
    let next_data = obmd_data.get(aligned_offset..)?;

    if next_data.starts_with(OBMD_MAGIC) {
        return Some(aligned_offset);
    }

    let fill_byte = *next_data.first()?;

    if !FILL_BYTES.contains(&fill_byte) {
        return None;
    }

    let fill_size = next_data.iter().position(|b| *b != fill_byte)?;
    let next_offset = aligned_offset + fill_size;

    if next_offset.is_multiple_of(OBMD_ALIGNMENT) && next_data[fill_size..].starts_with(OBMD_MAGIC)
    {
        return Some(next_offset);
    }

    None
}

/// Walks and validates all entries in an OBMD container starting at `offset`
pub fn parse_obmd_container(file_data: &[u8], offset: usize) -> Result<OBMDContainer, OBMDError> {
    let obmd_data = file_data.get(offset..).ok_or(OBMDError)?;

    let mut container = OBMDContainer::default();
    let mut next_offset = Some(0);

    while let Some(entry_offset) = next_offset {
        // Stop at the first invalid entry
        let Some(header) = obmd_data.get(entry_offset..).and_then(parse_obmd_entry) else {
            break;
        };

        let entry = OBMDEntry {
            offset: entry_offset,
            header,
        };

        container.size = entry.data_end();
        next_offset = next_entry_offset(obmd_data, container.size);
        container.entries.push(entry);
    }

    if container.entries.is_empty() {
        return Err(OBMDError);
    }

    Ok(container)
}

/// Returns true if the entry data starts with a COMP header
pub fn is_compressed(entry_data: &[u8]) -> bool {
    entry_data.starts_with(COMP_MAGIC)
}

/// Converts an entry name into a safe file name
fn sanitize_name(name: &str) -> String {
    let mut file_name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.,+@#".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();

    // No hidden files, or "." / ".." path components
    if file_name.starts_with('.') {
        file_name.insert(0, '_');
    }

    file_name
}

/// Returns a unique output file name for each entry.
///
/// Files are named after their entry; if more than one entry has the same name, each of those
/// entries' file names is suffixed with the entry's offset in the file data (e.g. `support-pkg-0x00747424`).
fn entry_file_names(entries: &[OBMDEntry], container_offset: usize) -> Vec<String> {
    let mut name_counts: HashMap<String, usize> = HashMap::new();

    for entry in entries {
        *name_counts
            .entry(sanitize_name(&entry.header.name))
            .or_default() += 1;
    }

    let mut used_names: HashSet<String> = HashSet::new();
    let mut file_names: Vec<String> = Vec::new();

    for entry in entries {
        let base_name = sanitize_name(&entry.header.name);

        let mut file_name = if name_counts[&base_name] > 1 {
            format!("{}-{:#010x}", base_name, container_offset + entry.offset)
        } else {
            base_name
        };

        while used_names.contains(&file_name) {
            file_name.push('_');
        }

        used_names.insert(file_name.clone());
        file_names.push(file_name);
    }

    file_names
}

/// Validate and extract OpenBoot OBMD dropin container entries.
///
/// Each entry is written to a file named after the entry. Compressed (COMP / Sun LZW) entries are
/// decompressed, and only the decompressed data is written; if decompression fails, the raw entry
/// data is written instead.
pub fn extract_obmd(
    file_data: &[u8],
    offset: usize,
    output_directory: Option<&str>,
) -> ExtractionResult {
    let mut result = ExtractionResult {
        ..Default::default()
    };

    if let Ok(container) = parse_obmd_container(file_data, offset) {
        result.size = Some(container.size);
        result.success = true;

        if output_directory.is_some() {
            let chroot = Chroot::new(output_directory);
            let file_names = entry_file_names(&container.entries, offset);

            for (entry, file_name) in container.entries.iter().zip(file_names) {
                let entry_data = &file_data[offset + entry.data_start()..offset + entry.data_end()];

                let decompressed_data = if is_compressed(entry_data) {
                    sun_comp_decompress(entry_data)
                        .ok()
                        .map(|output| output.data)
                } else {
                    None
                };

                let output_data = decompressed_data.as_deref().unwrap_or(entry_data);

                if !chroot.create_file(&file_name, output_data) {
                    result.success = false;
                    break;
                }
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extractors::sunlzw::tests::{sun_comp_compress, test_data};

    /// Reference checksum: one's complement sum of 16-bit words, accumulated modulo 2^32
    fn reference_checksum(entry: &[u8]) -> usize {
        let mut sum: u64 = 0;
        for (i, word) in entry.chunks(2).enumerate() {
            if i == 4 || i == 5 {
                continue;
            }
            let mut padded = [0u8; 2];
            padded[..word.len()].copy_from_slice(word);
            sum += u16::from_be_bytes(padded) as u64;
        }
        let mut sum = sum % (1 << 32);
        while sum > 0xFFFF {
            sum = (sum & 0xFFFF) + (sum >> 16);
        }
        (!sum & 0xFFFF) as usize
    }

    /// Builds an OBMD entry (header + data, no padding)
    fn make_entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut entry = Vec::new();
        entry.extend_from_slice(b"OBMD");
        entry.extend_from_slice(&(data.len() as u32).to_be_bytes());
        entry.extend_from_slice(&[0; 8]);
        let mut name_field = [0u8; 16];
        name_field[..name.len()].copy_from_slice(name.as_bytes());
        entry.extend_from_slice(&name_field);
        entry.extend_from_slice(data);
        let checksum = reference_checksum(&entry) as u32;
        entry[8..12].copy_from_slice(&checksum.to_be_bytes());
        entry
    }

    /// Appends an entry, padding to the next 4-byte boundary with 0x01 bytes as seen in real images
    fn append_entry(image: &mut Vec<u8>, name: &str, data: &[u8]) {
        image.extend_from_slice(&make_entry(name, data));
        while !image.len().is_multiple_of(4) {
            image.push(0x01);
        }
    }

    #[test]
    fn checksum_matches_reference() {
        let entry = make_entry("test", b"\x12\x34\x56");
        assert_eq!(obmd_checksum(&entry), reference_checksum(&entry));

        // Large enough for the 32-bit accumulator to wrap
        let entry = make_entry("big", &[0xFF; 300_000]);
        let checksum = u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize;
        assert_eq!(obmd_checksum(&entry), checksum);

        // An accumulator that does not wrap gives a different result
        let mut sum: u64 = 0;
        for (i, word) in entry.chunks(2).enumerate() {
            if i != 4 && i != 5 {
                sum += u16::from_be_bytes([word[0], word[1]]) as u64;
            }
        }
        while sum > 0xFFFF {
            sum = (sum & 0xFFFF) + (sum >> 16);
        }
        assert_ne!((!sum & 0xFFFF) as usize, checksum);
    }

    #[test]
    fn parse_container_with_padding_and_fill() {
        let compressed_data = test_data(3001);
        let comp = sun_comp_compress(&compressed_data);

        let mut image = Vec::new();
        append_entry(&mut image, "first", &test_data(1000));
        append_entry(&mut image, "comp", &comp);
        append_entry(&mut image, "odd", b"\x01\x02\x03\x04\x05\x06");

        // Zero fill up to an aligned address, then more entries
        image.resize(0x4000, 0);
        let second_group = image.len();
        append_entry(&mut image, "pkg", b"abcd");
        append_entry(&mut image, "pkg", b"efgh");
        let container_size = image.len();

        // Trailing data that is not part of the container
        image.extend_from_slice(&[0; 64]);
        image.extend_from_slice(b"junk");

        // Container starts at a non-zero offset
        let mut file_data = b"leading data".to_vec();
        let offset = file_data.len();
        file_data.extend_from_slice(&image);

        let container = parse_obmd_container(&file_data, offset).unwrap();
        let names: Vec<&str> = container
            .entries
            .iter()
            .map(|entry| entry.header.name.as_str())
            .collect();
        assert_eq!(names, vec!["first", "comp", "odd", "pkg", "pkg"]);
        assert_eq!(container.entries[3].offset, second_group);
        assert_eq!(container.size, container_size);

        let entry = &container.entries[1];
        let entry_data = &file_data[offset + entry.data_start()..offset + entry.data_end()];
        assert!(is_compressed(entry_data));
        assert_eq!(
            sun_comp_decompress(entry_data).unwrap().data,
            compressed_data
        );

        let result = extract_obmd(&file_data, offset, None);
        assert!(result.success);
        assert_eq!(result.size, Some(container_size));

        let file_names = entry_file_names(&container.entries, offset);
        assert_eq!(
            file_names,
            vec![
                "first".to_string(),
                "comp".to_string(),
                "odd".to_string(),
                format!("pkg-{:#010x}", offset + second_group),
                format!("pkg-{:#010x}", offset + second_group + 36),
            ]
        );
    }

    #[test]
    fn parse_container_stops_at_bad_checksum() {
        let mut image = Vec::new();
        append_entry(&mut image, "good", b"good data");
        let first_size = 32 + 9;
        let second = image.len();
        append_entry(&mut image, "bad", b"bad data");
        image[second + 35] ^= 0x01;

        let container = parse_obmd_container(&image, 0).unwrap();
        assert_eq!(container.entries.len(), 1);
        assert_eq!(container.size, first_size);

        // First entry invalid: no container
        assert!(parse_obmd_container(&image, second).is_err());
        assert!(!extract_obmd(&image, second, None).success);
    }

    #[test]
    fn parse_entry_header_rejects_bad_headers() {
        let entry = make_entry("name", b"data");
        assert!(parse_obmd_entry(&entry).is_some());

        // Truncated data
        assert!(parse_obmd_entry(&entry[..entry.len() - 1]).is_none());

        // Bad magic
        let mut bad = entry.clone();
        bad[3] = b'X';
        assert!(parse_obmd_entry_header(&bad).is_err());

        // Checksum field larger than 16 bits
        let mut bad = entry.clone();
        bad[9] = 1;
        assert!(parse_obmd_entry_header(&bad).is_err());

        // Empty name, unprintable name, garbage after the name's NULL terminator
        for (index, value) in [(16, 0), (17, 0x80), (22, b'x')] {
            let mut bad = entry.clone();
            bad[index] = value;
            assert!(parse_obmd_entry_header(&bad).is_err());
        }

        // A 16-character name needs no NULL terminator
        let entry = make_entry("sixteen-chars-ab", b"data");
        assert_eq!(
            parse_obmd_entry_header(&entry).unwrap().name,
            "sixteen-chars-ab"
        );
    }

    #[test]
    fn sanitize_entry_names() {
        assert_eq!(sanitize_name("pci1000,70"), "pci1000,70");
        assert_eq!(sanitize_name("../x/y"), "_.._x_y");
        assert_eq!(sanitize_name(".."), "_..");
    }
}
