//! Decoder for the Sun variant of Unix `compress` (LZW), as used by Sun/Oracle OpenBoot.
//!
//! The stream layout is:
//!
//! - Two magic bytes, `1F 9E` (standard `compress` uses `1F 9D`)
//! - One flag byte; the low 5 bits give the maximum code width in bits (14 in all observed samples)
//! - LZW codes, packed LSB-first, starting at 9 bits wide
//!
//! Unlike standard `compress`:
//!
//! - Code 256 is CLEAR and code 257 marks the end of the stream; the first dictionary code is 258
//! - Codes are not packed in groups, so there is no padding when the code width changes or after a CLEAR
//!
//! The code width grows by one bit as soon as the next free dictionary code no longer fits in the current
//! width; once the dictionary is full, it is not modified again until a CLEAR code is received.

use crate::extractors::common::{Chroot, ExtractionResult, Extractor, ExtractorType};
use crate::structures::sunlzw::parse_sun_comp_header;

/// Sun LZW magic bytes
pub const SUNLZW_MAGIC: &[u8] = b"\x1F\x9E";

/// Size of the Sun LZW stream header (magic bytes + flag byte)
pub const SUNLZW_HEADER_SIZE: usize = 3;

/// Smallest supported maximum code width
pub const SUNLZW_MIN_MAX_BITS: usize = 9;

/// Largest supported maximum code width
pub const SUNLZW_MAX_MAX_BITS: usize = 16;

/// Mask applied to the flag byte to get the maximum code width
const MAX_BITS_MASK: u8 = 0x1F;

/// Code width at the start of the stream, and after every CLEAR code
const INITIAL_BITS: usize = 9;

/// Code that resets the dictionary
const CLEAR_CODE: usize = 256;

/// Code that marks the end of the compressed data
const EOF_CODE: usize = 257;

/// First code assigned to a dictionary entry
const FIRST_FREE_CODE: usize = 258;

/// Error returned when the data is not a valid Sun LZW stream
#[derive(Debug, Clone)]
pub struct SunLZWError;

/// Result of a successful Sun LZW decompression
#[derive(Debug, Default, Clone)]
pub struct SunLZWOutput {
    /// The decompressed data
    pub data: Vec<u8>,
    /// Number of bytes of input consumed, including the 3-byte header
    pub size: usize,
    /// True if the stream was terminated by an EOF code (rather than by running out of input)
    pub eof: bool,
}

/// Decompress a Sun LZW stream, starting at the `1F 9E` magic bytes.
///
/// Decompression fails if the stream is malformed or if it would produce more than `max_output_size` bytes.
///
/// ## Example
///
/// ```
/// use binwalk::extractors::sunlzw::sunlzw_decompress;
///
/// // "ABAB": codes 'A', 'B', 258 ("AB"), then EOF (257); 9 bits each, LSB-first
/// let stream = b"\x1F\x9E\x0E\x41\x84\x08\x0C\x08";
///
/// let output = sunlzw_decompress(stream, 1024).unwrap();
/// assert_eq!(output.data, b"ABAB");
/// assert!(output.eof);
/// ```
pub fn sunlzw_decompress(
    lzw_data: &[u8],
    max_output_size: usize,
) -> Result<SunLZWOutput, SunLZWError> {
    let header = lzw_data.get(0..SUNLZW_HEADER_SIZE).ok_or(SunLZWError)?;

    if &header[0..SUNLZW_MAGIC.len()] != SUNLZW_MAGIC {
        return Err(SunLZWError);
    }

    let max_bits = (header[2] & MAX_BITS_MASK) as usize;

    if !(SUNLZW_MIN_MAX_BITS..=SUNLZW_MAX_MAX_BITS).contains(&max_bits) {
        return Err(SunLZWError);
    }

    let codes = &lzw_data[SUNLZW_HEADER_SIZE..];
    let total_bits = codes.len() * 8;
    let max_codes: usize = 1 << max_bits;

    // Each dictionary entry is a prefix code plus one suffix byte; codes below 256 are literals
    let mut prefixes: Vec<u16> = vec![0; max_codes];
    let mut suffixes: Vec<u8> = vec![0; max_codes];

    // Holds a dictionary entry's bytes, in reverse order, while it is being expanded
    let mut stack: Vec<u8> = Vec::with_capacity(max_codes);

    let mut output = SunLZWOutput::default();
    let mut code_bits: usize = INITIAL_BITS;
    let mut next_free_code: usize = FIRST_FREE_CODE;
    let mut previous_code: Option<usize> = None;
    let mut first_byte: u8 = 0;
    let mut bit_offset: usize = 0;

    loop {
        // Grow the code width once the next dictionary code no longer fits
        if next_free_code > (1 << code_bits) - 1 && code_bits < max_bits {
            code_bits += 1;
        }

        // Stop if there is not enough data left for another code
        if bit_offset + code_bits > total_bits {
            break;
        }

        // Codes are at most 16 bits wide, so they always fit in 3 bytes
        let byte_offset = bit_offset / 8;
        let mut bits: usize = 0;
        for (i, byte) in codes.iter().skip(byte_offset).take(3).enumerate() {
            bits |= (*byte as usize) << (i * 8);
        }
        let code = (bits >> (bit_offset % 8)) & ((1 << code_bits) - 1);
        bit_offset += code_bits;

        if code == CLEAR_CODE {
            code_bits = INITIAL_BITS;
            next_free_code = FIRST_FREE_CODE;
            previous_code = None;
            continue;
        }

        if code == EOF_CODE {
            output.eof = true;
            break;
        }

        match previous_code {
            None => {
                // The first code after the start of the stream or a CLEAR must be a literal
                if code >= CLEAR_CODE || output.data.len() >= max_output_size {
                    return Err(SunLZWError);
                }

                first_byte = code as u8;
                output.data.push(first_byte);
            }
            Some(previous) => {
                stack.clear();

                let mut current = code;

                if code == next_free_code {
                    // Special case: the code is the entry about to be added, previous + previous[0]
                    stack.push(first_byte);
                    current = previous;
                } else if code > next_free_code {
                    return Err(SunLZWError);
                }

                // Walk the prefix chain back to the literal at the start of this entry
                while current >= CLEAR_CODE {
                    stack.push(suffixes[current]);
                    current = prefixes[current] as usize;
                }

                first_byte = current as u8;
                stack.push(first_byte);

                if output.data.len() + stack.len() > max_output_size {
                    return Err(SunLZWError);
                }

                output.data.extend(stack.iter().rev());

                // Add previous + first byte of this entry to the dictionary, unless it is full
                if next_free_code < max_codes {
                    prefixes[next_free_code] = previous as u16;
                    suffixes[next_free_code] = first_byte;
                    next_free_code += 1;
                }
            }
        }

        previous_code = Some(code);
    }

    output.size = SUNLZW_HEADER_SIZE + bit_offset.div_ceil(8);

    Ok(output)
}

/// Largest decompressed size accepted from a COMP header; bounds memory use for crafted headers
pub const MAX_COMP_DECOMPRESSED_SIZE: usize = 256 * 1024 * 1024;

/// Defines the internal extractor function for Sun COMP / LZW compressed data
///
/// ```
/// use std::io::ErrorKind;
/// use std::process::Command;
/// use binwalk::extractors::common::ExtractorType;
/// use binwalk::extractors::sunlzw::sun_comp_extractor;
///
/// match sun_comp_extractor().utility {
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
pub fn sun_comp_extractor() -> Extractor {
    Extractor {
        utility: ExtractorType::Internal(extract_sun_comp),
        ..Default::default()
    }
}

/// Result of decompressing COMP data
#[derive(Debug, Default, Clone)]
pub struct SunCompOutput {
    /// The decompressed data
    pub data: Vec<u8>,
    /// Size of the COMP data, including the 16-byte COMP header
    pub size: usize,
}

/// Decompresses COMP data (a COMP header followed by a Sun LZW stream).
///
/// Succeeds only if the stream decompresses to exactly the size declared in the COMP header.
pub fn sun_comp_decompress(comp_data: &[u8]) -> Result<SunCompOutput, SunLZWError> {
    let comp_header = parse_sun_comp_header(comp_data).map_err(|_| SunLZWError)?;

    if comp_header.decompressed_size > MAX_COMP_DECOMPRESSED_SIZE {
        return Err(SunLZWError);
    }

    let lzw_data = comp_data
        .get(comp_header.header_size..comp_header.compressed_size)
        .ok_or(SunLZWError)?;

    let lzw_output = sunlzw_decompress(lzw_data, comp_header.decompressed_size)?;

    if lzw_output.data.len() != comp_header.decompressed_size {
        return Err(SunLZWError);
    }

    Ok(SunCompOutput {
        data: lzw_output.data,
        size: comp_header.compressed_size,
    })
}

/// Internal extractor for Sun COMP / LZW compressed data
pub fn extract_sun_comp(
    file_data: &[u8],
    offset: usize,
    output_directory: Option<&str>,
) -> ExtractionResult {
    const OUTPUT_FILE_NAME: &str = "decompressed.bin";

    let mut result = ExtractionResult {
        ..Default::default()
    };

    if let Some(comp_data) = file_data.get(offset..)
        && let Ok(comp_output) = sun_comp_decompress(comp_data)
    {
        result.size = Some(comp_output.size);
        result.success = true;

        if output_directory.is_some() {
            let chroot = Chroot::new(output_directory);
            result.success = chroot.create_file(OUTPUT_FILE_NAME, &comp_output.data);
        }
    }

    result
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Packs codes LSB-first, tracking the code width the same way the decoder does
    struct CodeWriter {
        data: Vec<u8>,
        bit_buffer: usize,
        bit_count: usize,
        code_bits: usize,
        max_bits: usize,
        decoder_free_code: usize,
        first_code: bool,
    }

    impl CodeWriter {
        fn new(max_bits: usize) -> CodeWriter {
            CodeWriter {
                data: vec![0x1F, 0x9E, max_bits as u8],
                bit_buffer: 0,
                bit_count: 0,
                code_bits: INITIAL_BITS,
                max_bits,
                decoder_free_code: FIRST_FREE_CODE,
                first_code: true,
            }
        }

        fn emit(&mut self, code: usize) {
            if self.decoder_free_code > (1 << self.code_bits) - 1 && self.code_bits < self.max_bits
            {
                self.code_bits += 1;
            }

            self.bit_buffer |= code << self.bit_count;
            self.bit_count += self.code_bits;
            while self.bit_count >= 8 {
                self.data.push(self.bit_buffer as u8);
                self.bit_buffer >>= 8;
                self.bit_count -= 8;
            }

            if code == CLEAR_CODE {
                self.code_bits = INITIAL_BITS;
                self.decoder_free_code = FIRST_FREE_CODE;
                self.first_code = true;
            } else {
                // The decoder adds a dictionary entry for every code except the first one
                if !self.first_code && self.decoder_free_code < (1 << self.max_bits) {
                    self.decoder_free_code += 1;
                }
                self.first_code = false;
            }
        }

        fn finish(mut self) -> Vec<u8> {
            if self.bit_count > 0 {
                self.data.push(self.bit_buffer as u8);
            }
            self.data
        }
    }

    /// Sun LZW encoder; if clear_when_full is set, a CLEAR code is emitted whenever the dictionary fills up
    pub fn sunlzw_compress(data: &[u8], max_bits: usize, clear_when_full: bool) -> Vec<u8> {
        let max_codes: usize = 1 << max_bits;
        let mut writer = CodeWriter::new(max_bits);
        let mut dictionary: HashMap<(usize, u8), usize> = HashMap::new();
        let mut next_free_code = FIRST_FREE_CODE;

        if let Some((first, rest)) = data.split_first() {
            let mut current: usize = *first as usize;

            for byte in rest {
                if let Some(code) = dictionary.get(&(current, *byte)) {
                    current = *code;
                    continue;
                }

                writer.emit(current);

                if next_free_code < max_codes {
                    dictionary.insert((current, *byte), next_free_code);
                    next_free_code += 1;
                } else if clear_when_full {
                    writer.emit(CLEAR_CODE);
                    dictionary.clear();
                    next_free_code = FIRST_FREE_CODE;
                }

                current = *byte as usize;
            }

            writer.emit(current);
        }

        writer.emit(EOF_CODE);
        writer.finish()
    }

    /// Generates compressible pseudo-random test data
    pub fn test_data(size: usize) -> Vec<u8> {
        let mut state: u32 = 0x1234_5678;
        let words: [&[u8]; 6] = [
            b"hello ",
            b"world ",
            b"OpenBoot ",
            b"\x00\x00\x00",
            b"aaaaaaaa",
            b"FCode ",
        ];
        let mut data = Vec::with_capacity(size);
        while data.len() < size {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            if state & 0x100 != 0 {
                data.extend_from_slice(words[(state >> 16) as usize % words.len()]);
            } else {
                data.push((state >> 24) as u8);
            }
        }
        data.truncate(size);
        data
    }

    #[test]
    fn decompress_literals_and_special_case() {
        // Exercises the code == next_free_code special case
        let data = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab";
        let stream = sunlzw_compress(data, 14, false);
        let output = sunlzw_decompress(&stream, 1024).unwrap();
        assert_eq!(output.data, data);
        assert!(output.eof);
        assert_eq!(output.size, stream.len());
    }

    #[test]
    fn decompress_round_trip_growing_width() {
        let data = test_data(200_000);
        let stream = sunlzw_compress(&data, 14, false);
        assert!(stream.len() < data.len());
        let output = sunlzw_decompress(&stream, data.len()).unwrap();
        assert_eq!(output.data, data);
        assert!(output.eof);
        assert_eq!(output.size, stream.len());
    }

    #[test]
    fn decompress_round_trip_with_clear_codes() {
        for max_bits in [9, 12, 16] {
            let data = test_data(150_000);
            let stream = sunlzw_compress(&data, max_bits, true);
            let output = sunlzw_decompress(&stream, data.len()).unwrap();
            assert_eq!(output.data, data, "max_bits = {max_bits}");
            assert!(output.eof);
        }
    }

    #[test]
    fn decompress_round_trip_full_dictionary() {
        // The dictionary fills up and is never cleared
        let data = test_data(100_000);
        let stream = sunlzw_compress(&data, 10, false);
        let output = sunlzw_decompress(&stream, data.len()).unwrap();
        assert_eq!(output.data, data);
    }

    #[test]
    fn decompress_trailing_padding_ignored() {
        let data = test_data(1000);
        let mut stream = sunlzw_compress(&data, 14, false);
        let stream_size = stream.len();
        stream.extend_from_slice(&[0, 0, 0, 0]);
        let output = sunlzw_decompress(&stream, data.len()).unwrap();
        assert_eq!(output.data, data);
        assert_eq!(output.size, stream_size);
    }

    #[test]
    fn decompress_rejects_bad_input() {
        let stream = sunlzw_compress(b"some test data, some test data", 14, false);

        // Standard compress magic
        let mut bad_magic = stream.clone();
        bad_magic[1] = 0x9D;
        assert!(sunlzw_decompress(&bad_magic, 1024).is_err());

        // Invalid maximum code widths
        for flag in [8, 17] {
            let mut bad_flag = stream.clone();
            bad_flag[2] = flag;
            assert!(sunlzw_decompress(&bad_flag, 1024).is_err());
        }

        // Output limit exceeded
        assert!(sunlzw_decompress(&stream, 10).is_err());

        // Truncated header
        assert!(sunlzw_decompress(b"\x1F\x9E", 1024).is_err());

        // First code is not a literal: 300, 9 bits
        assert!(sunlzw_decompress(b"\x1F\x9E\x0E\x2C\x01", 1024).is_err());

        // Code past the next free code: 'A', then 300
        assert!(sunlzw_decompress(b"\x1F\x9E\x0E\x41\x58\x02", 1024).is_err());
    }

    /// Wraps a Sun LZW stream in a COMP header
    pub fn sun_comp_compress(data: &[u8]) -> Vec<u8> {
        let stream = sunlzw_compress(data, 14, false);
        let mut comp = Vec::new();
        comp.extend_from_slice(b"COMP");
        comp.extend_from_slice(&((stream.len() + 16) as u32).to_be_bytes());
        comp.extend_from_slice(b"COMP");
        comp.extend_from_slice(&(data.len() as u32).to_be_bytes());
        comp.extend_from_slice(&stream);
        comp
    }

    #[test]
    fn comp_decompress() {
        let data = test_data(5000);
        let comp = sun_comp_compress(&data);
        let output = sun_comp_decompress(&comp).unwrap();
        assert_eq!(output.data, data);
        assert_eq!(output.size, comp.len());

        // Trailing data is not included in the reported size
        let mut padded = comp.clone();
        padded.extend_from_slice(b"\x01\x01OBMD");
        let output = sun_comp_decompress(&padded).unwrap();
        assert_eq!(output.size, comp.len());

        let result = extract_sun_comp(&padded, 0, None);
        assert!(result.success);
        assert_eq!(result.size, Some(comp.len()));
    }

    #[test]
    fn comp_decompress_rejects_size_mismatch() {
        let data = test_data(5000);
        let comp = sun_comp_compress(&data);

        // Declared decompressed size too large, then too small
        for size in [data.len() + 1, data.len() - 1] {
            let mut bad = comp.clone();
            bad[12..16].copy_from_slice(&(size as u32).to_be_bytes());
            assert!(sun_comp_decompress(&bad).is_err());
        }

        // Truncated compressed data
        assert!(sun_comp_decompress(&comp[..comp.len() - 1]).is_err());

        // Second magic missing
        let mut bad = comp.clone();
        bad[8] = b'X';
        assert!(sun_comp_decompress(&bad).is_err());
        assert!(!extract_sun_comp(&bad, 0, None).success);
    }

    #[test]
    fn decompress_without_eof() {
        // 'A', 'B', no EOF code
        let output = sunlzw_decompress(b"\x1F\x9E\x0E\x41\x84\x00", 1024).unwrap();
        assert_eq!(output.data, b"AB");
        assert!(!output.eof);
    }
}
