//! Apple MediaLibrary sort keys, reverse engineered from the device DB.
//!
//! `sort_map` maps each distinct name to:
//! - `name_order` = (1-based rank in sort_key byte order) << 32 — low 32 bits
//!   are always 0 on-device, which leaves the whole low half free for
//!   midpoint insertion of new names without re-ranking.
//! - `name_section` = first-letter bucket: a-z => 0-25, digit => 26, other/empty => 27.
//! - `sort_key` = 0x30 + per-letter primary weights (A=0x2B, +2 per letter,
//!   case-folded; digits/punctuation carry no primary weight) + a secondary
//!   tail. Only the primary part affects ordering between distinct names.

use rusqlite::Connection;

const LETTER_BASE: u8 = 0x2B;

pub fn section_of(name: &str) -> i64 {
    for c in name.chars() {
        if c.is_ascii_alphabetic() {
            return (c.to_ascii_uppercase() as u8 - b'A') as i64;
        }
        if c.is_ascii_digit() {
            return 26;
        }
    }
    27
}

/// Primary weights + fixed tail. Matches the device format for pure-Latin
/// names; non-Latin scripts are approximated (they still land in section 27).
pub fn sort_key(name: &str) -> Vec<u8> {
    let mut key = vec![0x30u8];
    for c in name.chars() {
        if c.is_ascii_alphabetic() {
            key.push(LETTER_BASE + 2 * (c.to_ascii_lowercase() as u8 - b'a'));
        }
    }
    key.push(0x01);
    key.push((name.chars().count() as u8).saturating_add(4).min(0x7F));
    key.push(0x01);
    key.push(0xDC);
    key.push(0x00);
    key
}

/// Allocates unique `name_order` values for new sort_map rows by midpoint
/// insertion between the neighbouring existing keys.
pub struct SortAllocator {
    entries: Vec<(Vec<u8>, i64)>,
}

const STEP: i64 = 1 << 32;

impl SortAllocator {
    pub fn load(conn: &Connection) -> rusqlite::Result<Self> {
        let mut stmt = conn.prepare("SELECT sort_key, name_order FROM sort_map")?;
        let mut entries: Vec<(Vec<u8>, i64)> = stmt
            .query_map([], |r| {
                let key = match r.get_ref(0)? {
                    rusqlite::types::ValueRef::Blob(b) => b.to_vec(),
                    rusqlite::types::ValueRef::Text(t) => t.to_vec(),
                    _ => Vec::new(),
                };
                Ok((key, r.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Self { entries })
    }

    /// Order value for `name`, inserting a sort_map row if absent.
    /// Empty names keep the device convention: order 0, section 27, no row.
    pub fn order_for(&mut self, conn: &Connection, name: &str) -> rusqlite::Result<i64> {
        if name.is_empty() {
            return Ok(0);
        }
        if let Ok(existing) = conn.query_row(
            "SELECT name_order FROM sort_map WHERE name = ?1",
            [name],
            |r| r.get(0),
        ) {
            return Ok(existing);
        }
        let key = sort_key(name);
        let order = self.midpoint(&key);
        conn.execute(
            "INSERT INTO sort_map (name, name_order, name_section, sort_key) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![name, order, section_of(name), key],
        )?;
        let pos = self
            .entries
            .binary_search_by(|(k, _)| k.as_slice().cmp(&key))
            .unwrap_or_else(|e| e);
        self.entries.insert(pos, (key, order));
        Ok(order)
    }

    fn midpoint(&self, key: &[u8]) -> i64 {
        let pos = self
            .entries
            .binary_search_by(|(k, _)| k.as_slice().cmp(key))
            .unwrap_or_else(|e| e);
        // Entries are sorted by key and orders increase with rank, so the
        // neighbours at pos-1 / pos bracket any new key.
        let lo = pos
            .checked_sub(1)
            .and_then(|j| self.entries.get(j))
            .map(|e| e.1);
        let hi = self.entries.get(pos).map(|e| e.1);
        match (lo, hi) {
            (Some(l), Some(h)) if h - l > 1 => l + (h - l) / 2,
            (Some(l), _) => l + STEP,
            (None, Some(h)) => (h - STEP).max(STEP / 2),
            (None, None) => STEP,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_format() {
        // "Sulaiman" on device: 304F53412B3B432B45 01 0C 01 DC 0B 00
        let k = sort_key("Sulaiman");
        assert_eq!(
            &k[..9],
            &[0x30, 0x4F, 0x53, 0x41, 0x2B, 0x3B, 0x43, 0x2B, 0x45]
        );
        assert_eq!(k[9], 0x01);
    }

    #[test]
    fn weights_are_case_folded() {
        assert_eq!(sort_key("ABC"), sort_key("abc"));
    }

    #[test]
    fn sections() {
        assert_eq!(section_of("Argema"), 0);
        assert_eq!(section_of("hello"), 7);
        assert_eq!(section_of("4 Non Blondes"), 26);
        assert_eq!(section_of(""), 27);
        assert_eq!(section_of("吾"), 27);
    }
}
