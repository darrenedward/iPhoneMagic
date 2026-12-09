//! # iTunesCDB inspection — Phase 2.5
//!
//! The format: `mhbd` outer header (variable), zlib stream, `mhsd` dataset
//! children, `mhlt`/`mhit`/`mhod` chunk tree with HASH58 / HASH72 / HASHAB
//! integrity seals on top.
//!
//! For now this module does **inspection only** (read + parse header + datasets
//! metadata). A full read/write implementation is gated behind Phase 3b and
//! will be off-loaded to [`libopod-rs`] once we are ready for writes.
//!
//! Reference format docs (not binding): raleighlittles/iTunesDB-Parser, libgpod
//! http://www.ipodlinux.org/ITunesDB

use anyhow::{anyhow, Result};
use byteorder::{LittleEndian, ReadBytesExt};
use std::io::{Cursor, Read as _, Seek, SeekFrom};

/// Header of the top `mhbd` record, hex.
#[derive(Debug, Clone)]
pub struct CdbHeader {
    pub header_length: u32,
    /// total header size padding for
    pub total_size: u32,
    pub num_datasets: u32,
    pub version: u32,
    pub serial_id: u32,
    pub library_cb_scheme: u32,
    pub library_cb_indicator: u32,
    pub compression_flag: u16,
    pub hashab_checksum_prefix: Option<[u8; 2]>,
}

/// One top-level dataset (e.g. type 1=Library, type 4=Photo, type 3=Playlist,
/// type 5=Smartlist).
#[derive(Debug, Clone)]
pub struct CdbDataset {
    pub kind: u32,
    pub header_length: u32,
    pub total_length: u32,
    /// Offset within the outer file, for rewriting.
    pub offset: u64,
}

pub struct CdbInspection {
    pub header: CdbHeader,
    pub datasets: Vec<CdbDataset>,
}

pub fn inspect(bytes: &[u8]) -> Result<CdbInspection> {
    if bytes.len() < 172 {
        return Err(anyhow!("too small for mhbd ({}/172)", bytes.len()));
    }
    let mut c = Cursor::new(bytes);
    let magic = c.read_u32::<LittleEndian>()?;
    if magic != u32::from_le_bytes(*b"mhbd") {
        return Err(anyhow!("bad magic 0x{magic:08x}"));
    }
    let header_length = c.read_u32::<LittleEndian>()?;
    let total_size = c.read_u32::<LittleEndian>()?;
    let _block_id = c.read_u32::<LittleEndian>()?;
    let version = c.read_u32::<LittleEndian>()?;
    let num_datasets = c.read_u32::<LittleEndian>()?;
    let serial_id = c.read_u32::<LittleEndian>()?;
    c.seek(SeekFrom::Start(0x18))?;
    let library_cb_scheme = c.read_u32::<LittleEndian>()?;
    c.seek(SeekFrom::Start(0x30))?;
    let library_cb_indicator = c.read_u32::<LittleEndian>()?;
    c.seek(SeekFrom::Start(0xa8))?;
    let compression_flag = c.read_u16::<LittleEndian>()?;
    let hashab_prefix = if compression_flag == 1 {
        c.seek(SeekFrom::Start(0xab))?;
        let mut p = [0u8; 2];
        c.read_exact(&mut p)?;
        Some(p)
    } else {
        None
    };

    let header = CdbHeader {
        header_length,
        total_size,
        num_datasets,
        version,
        serial_id,
        library_cb_scheme,
        library_cb_indicator,
        compression_flag,
        hashab_checksum_prefix: hashab_prefix,
    };

    // Try to walk public dataset count. zlib stream starts after the header.
    let mut datasets = Vec::new();
    if compression_flag == 1 {
        let compressed = &bytes[header_length as usize..];
        let mut z = flate2::read::ZlibDecoder::new(compressed).take(256 * 1024 * 1024);
        let mut payload = Vec::with_capacity(bytes.len() * 4);
        z.read_to_end(&mut payload)
            .map_err(|e| anyhow!("zlib: {}", e))?;

        let mut pc = Cursor::new(&payload[..]);
        let mut offset: u64 = header_length as u64;
        loop {
            if pc.position() + 16 > payload.len() as u64 {
                break;
            }
            let tag = pc.read_u32::<LittleEndian>()?;
            if tag != u32::from_le_bytes(*b"mhsd") {
                return Err(anyhow!(
                    "expected mhsd at stream offset 0x{:x}",
                    pc.position() - 4
                ));
            }
            let header_len = pc.read_u32::<LittleEndian>()?;
            let total_len = pc.read_u32::<LittleEndian>()?;
            let kind = pc.read_u32::<LittleEndian>()?;
            datasets.push(CdbDataset {
                kind,
                header_length: header_len,
                total_length: total_len,
                offset,
            });

            let total = total_len as i64 - 16;
            // If kind is 1 (tracks), walk the mhlt record inside
            if kind == 1 {
                let list_off = pc.position();
                let list_tag = pc.read_u32::<LittleEndian>()?;
                if list_tag != u32::from_le_bytes(*b"mhlt") {
                    return Err(anyhow!("dataset 1 missing mhlt list tag"));
                }
                let _mhlt_len = pc.read_u32::<LittleEndian>()?; // header length
                let _mhlist_item_count = pc.read_u32::<LittleEndian>()?; // # of mhit
                                                                         // Each mhit chunk:
                while pc.position() + 4 < list_off + total as u64 {
                    if pc.position() + 16 > payload.len() as u64 {
                        break;
                    }
                    let track_tag = pc.read_u32::<LittleEndian>()?;
                    if track_tag == u32::from_le_bytes(*b"mhit") {
                        let _hdr_len = pc.read_u32::<LittleEndian>()?;
                        let _total = pc.read_u32::<LittleEndian>()?;
                        let _num_mhod = pc.read_u32::<LittleEndian>()?;
                        let _track_id = pc.read_u32::<LittleEndian>()?;
                        let _visible = pc.read_u32::<LittleEndian>()?;
                        let _unk = pc.read_u32::<LittleEndian>()?; // playskip flag
                        let file_size = pc.read_u64::<LittleEndian>()?;
                        let _duration_ms = pc.read_u32::<LittleEndian>()?;
                        let _track_number = pc.read_u32::<LittleEndian>()?;
                        let _disc_number = pc.read_u32::<LittleEndian>()?;
                        let _album_id = pc.read_u64::<LittleEndian>()?;
                        let _artist_id = pc.read_u64::<LittleEndian>()?;
                        let _year = pc.read_u32::<LittleEndian>()?;
                        let _ = pc.seek(SeekFrom::Current(0x30));
                        // mhod-x: type 1=title, 2=location, 3=album, 4=artist
                        // We've reached the chunk-data child: walk up to num_mhod
                        // quick strip void children:
                        // Skip the padding to get to mhod (type string)
                        for _ in 0.._num_mhod {
                            let mhod_header_offset = pc.position();
                            let mhtag = pc.read_u32::<LittleEndian>()?;
                            if mhtag != u32::from_le_bytes(*b"mhod") {
                                break;
                            }
                            let _mhod_len = pc.read_u32::<LittleEndian>()?;
                            let _mhod_total_len = pc.read_u32::<LittleEndian>()?;
                            let _mhod_kind = pc.read_u32::<LittleEndian>()?;
                            let _index = pc.read_u32::<LittleEndian>()?;
                            let _string_length = pc.read_u32::<LittleEndian>()?;
                            let _type = pc.read_u32::<LittleEndian>()?;
                            let _position = pc.read_u32::<LittleEndian>()?;
                            let _charset = pc.read_u32::<LittleEndian>()?;
                            let _unk2 = pc.read_u32::<LittleEndian>()?;
                            // Seek back few bytes and read actual string
                            let _ = pc.seek(SeekFrom::Start(mhod_header_offset));
                            let _ = pc.seek(SeekFrom::Current(_mhod_len as i64));
                        }
                        return Err(anyhow!(
                            "TODO: mhit parsing. Saw one mhit entry of size {} bytes",
                            file_size
                        ));
                    } else {
                        // Skip past dataset blocks
                    }
                    let _newpos = pc.seek(SeekFrom::Current(16)); // guard
                }
            } else {
                pc.seek(SeekFrom::Current(total))?;
            }
            offset = offset + total_len as u64;
        }
    }

    Ok(CdbInspection { header, datasets })
}
