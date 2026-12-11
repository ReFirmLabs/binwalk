use binwalk::Binwalk;
use binwalk::structures::obmd::obmd_checksum;
use std::path::Path;

/// Sun LZW stream for "ABAB": codes 'A', 'B', 258 ("AB"), EOF (257); 9 bits each, LSB-first
const ABAB_LZW: &[u8] = b"\x1F\x9E\x0E\x41\x84\x08\x0C\x08";

/// Builds an OBMD entry, padded to a 4-byte boundary
fn obmd_entry(name: &str, data: &[u8]) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(b"OBMD");
    entry.extend_from_slice(&(data.len() as u32).to_be_bytes());
    entry.extend_from_slice(&[0; 8]);
    let mut name_field = [0u8; 16];
    name_field[..name.len()].copy_from_slice(name.as_bytes());
    entry.extend_from_slice(&name_field);
    entry.extend_from_slice(data);
    let checksum = obmd_checksum(&entry) as u32;
    entry[8..12].copy_from_slice(&checksum.to_be_bytes());
    while entry.len() % 4 != 0 {
        entry.push(0x01);
    }
    entry
}

/// Builds a COMP header + Sun LZW stream
fn comp_data(lzw: &[u8], decompressed_size: usize) -> Vec<u8> {
    let mut comp = Vec::new();
    comp.extend_from_slice(b"COMP");
    comp.extend_from_slice(&((lzw.len() + 16) as u32).to_be_bytes());
    comp.extend_from_slice(b"COMP");
    comp.extend_from_slice(&(decompressed_size as u32).to_be_bytes());
    comp.extend_from_slice(lzw);
    comp
}

/// Writes test data to a file and runs binwalk, with extraction, against it
fn run_binwalk(test_name: &str, file_data: &[u8]) -> (binwalk::AnalysisResults, String) {
    let test_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test_name);
    let _ = std::fs::remove_dir_all(&test_dir);
    std::fs::create_dir_all(&test_dir).unwrap();

    let file_path = test_dir.join("image.bin");
    std::fs::write(&file_path, file_data).unwrap();

    let output_directory = test_dir.join("extractions").display().to_string();

    let binwalker = Binwalk::configure(
        Some(file_path.display().to_string()),
        Some(output_directory.clone()),
        None,
        None,
        None,
        false,
    )
    .expect("Binwalk initialization failed");

    let results = binwalker.analyze(&binwalker.base_target_file, true);

    (results, output_directory)
}

#[test]
fn obmd_extraction() {
    let mut image = b"\x00\x00\x00\x00some leading data".to_vec();
    let offset = image.len();
    image.extend(obmd_entry("raw", b"raw entry data"));
    image.extend(obmd_entry("compressed", &comp_data(ABAB_LZW, 4)));
    let dup1 = image.len();
    image.extend(obmd_entry("dup", b"first"));
    let dup2 = image.len();
    image.extend(obmd_entry("dup", b"second"));
    let container_end = dup2 + 32 + b"second".len();
    image.extend_from_slice(b"\xFF\xFF\xFF\xFF trailing data");

    let (results, output_directory) = run_binwalk("obmd_extraction", &image);

    let obmd_results: Vec<_> = results
        .file_map
        .iter()
        .filter(|result| result.name == "obmd")
        .collect();
    assert_eq!(obmd_results.len(), 1);
    assert_eq!(obmd_results[0].offset, offset);
    assert_eq!(obmd_results[0].size, container_end - offset);
    assert!(
        obmd_results[0]
            .description
            .contains("4 entries (1 compressed)")
    );
    assert!(results.extractions[&obmd_results[0].id].success);

    let extracted =
        Path::new(&results.extractions[&obmd_results[0].id].output_directory).to_path_buf();
    assert!(extracted.starts_with(&output_directory));

    let read = |name: &str| std::fs::read(extracted.join(name)).unwrap();
    assert_eq!(read("raw"), b"raw entry data");
    assert_eq!(read("compressed"), b"ABAB");
    assert_eq!(read(&format!("dup-{dup1:#010x}")), b"first");
    assert_eq!(read(&format!("dup-{dup2:#010x}")), b"second");

    let _ = std::fs::remove_dir_all(Path::new(&output_directory).parent().unwrap());
}

#[test]
fn sunlzw_extraction() {
    let mut image = b"leading data".to_vec();
    let offset = image.len();
    let comp = comp_data(ABAB_LZW, 4);
    image.extend_from_slice(&comp);
    image.extend_from_slice(b"\x00\x00trailing data");

    let (results, output_directory) = run_binwalk("sunlzw_extraction", &image);

    assert_eq!(results.file_map.len(), 1);
    let result = &results.file_map[0];
    assert_eq!(result.name, "sunlzw");
    assert_eq!(result.offset, offset);
    assert_eq!(result.size, comp.len());

    let extraction = &results.extractions[&result.id];
    assert!(extraction.success);
    let decompressed =
        std::fs::read(Path::new(&extraction.output_directory).join("decompressed.bin")).unwrap();
    assert_eq!(decompressed, b"ABAB");

    let _ = std::fs::remove_dir_all(Path::new(&output_directory).parent().unwrap());
}
