//! iTunes Library.itlp hash-bag construction.
//!
//! Ported from the decompilation of Xilisoft ipodmanager.exe
//! (`IPhoneSqlite::MakeHashedSqliteDB` @ 0x7b4640, header builder
//! `FUN_0077ef80`, SHA-1 wrapper `FUN_00823870`). See ../ANALYSIS.md.

use anyhow::{ensure, Result};
use sha1::{Digest, Sha1};

pub const HDR_M: u8 = b'M';
pub const HDR_B: u8 = b'B';

/// The 16-hex-char FireWireGUID from the device capabilities plist
/// (`>FireWireGUID<` / `<string>` pairs, exactly 16 chars).
pub fn extract_firewire_guid(plist_xml: &str) -> Result<[u8; 8]> {
    let start = plist_xml
        .find(">FireWireGUID<")
        .and_then(|i| {
            plist_xml[i..]
                .find("<string>")
                .map(|j| i + j + "<string>".len())
        })
        .and_then(|s| plist_xml[s..].find("</string>").map(|e| (s, s + e)));
    ensure!(start.is_some(), "FireWireGUID not found in plist");
    let (s, e) = start.unwrap();
    let raw = &plist_xml[s..e];
    ensure!(
        raw.len() == 16,
        "FireWireGUID is {} chars, expected 16",
        raw.len()
    );
    let mut out = [0u8; 8];
    for (i, chunk) in raw.as_bytes().chunks(2).enumerate() {
        let hi = (chunk[0] as char).to_digit(16);
        let lo = (chunk[1] as char).to_digit(16);
        ensure!(hi.is_some() && lo.is_some(), "FireWireGUID is not hex");
        out[i] = ((hi.unwrap() << 4) | lo.unwrap()) as u8;
    }
    Ok(out)
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h = Sha1::new();
    h.update(data);
    h.finalize().into()
}

/// Build the hash bag for a whole library file:
///
/// ```text
/// [header (hdr_len − 20 bytes, FireWireGUID-seeded)]
/// [SHA1 of the per-block hash array (20 bytes)]
/// [SHA1 per 1024-byte block (20 bytes each)]
/// ```
///
/// `hdr_len` is the header selector byte interpreted as total header size:
/// 'M' (0x4D) = 77 bytes, 'B' (0x42) = 66 bytes, matching the decompiled
/// `local_1fc` arithmetic (`out[hdr-20]`, `memcpy(out, &hdr, hdr-20)`).
pub fn build_hash_bag(file: &[u8], hdr_len: usize, firewire_guid: [u8; 8]) -> Vec<u8> {
    let nblocks = file.len() / 1024;
    let mut out = vec![0u8; hdr_len + nblocks * 20];

    // Header: selector byte, zero padding, GUID seed.
    out[0] = hdr_len as u8;
    out[1..9].copy_from_slice(&firewire_guid);

    let mut off = hdr_len;
    for block in file.chunks(1024).take(nblocks) {
        out[off..off + 20].copy_from_slice(&sha1(block));
        off += 20;
    }

    // Final digest over the per-block hash array, placed at hdr_len−20.
    let final_digest = sha1(&out[hdr_len..hdr_len + nblocks * 20]);
    out[hdr_len - 20..hdr_len].copy_from_slice(&final_digest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guid_extraction() {
        let plist = "<key>FireWireGUID</key><string>0012ABCDEF0064FF</string>";
        let guid = extract_firewire_guid(plist).unwrap();
        assert_eq!(guid, [0x00, 0x12, 0xAB, 0xCD, 0xEF, 0x00, 0x64, 0xFF]);
    }

    #[test]
    fn rejects_short_guid() {
        assert!(extract_firewire_guid("<string>abc</string>").is_err());
    }

    #[test]
    fn bag_layout() {
        let data = vec![0xA5u8; 4096]; // 4 blocks
        let bag = build_hash_bag(&data, 0x4D, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(bag.len(), 0x4D + 4 * 20);
        assert_eq!(bag[0], HDR_M);
        assert_eq!(&bag[1..9], &[1, 2, 3, 4, 5, 6, 7, 8]);
        // first block hash position
        assert_ne!(&bag[0x4D..0x4D + 20], &[0u8; 20]);
    }
}
