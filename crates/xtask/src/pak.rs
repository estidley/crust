//! Reads and writes `.pak` files, where Chromium keeps its text and images.

use std::collections::BTreeMap;

const VERSION: u32 = 5;
const HEADER: usize = 12;
const ENTRY: usize = 6;
const ALIAS: usize = 4;

pub struct Pak {
    encoding: u32,
    pub items: BTreeMap<u16, Vec<u8>>,
    /// Numbers that share another item's contents, by that item's position.
    aliases: Vec<(u16, u16)>,
}

impl Pak {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        if u32_at(bytes, 0)? != VERSION {
            return None;
        }
        let items_len = usize::from(u16_at(bytes, 8)?);
        let aliases_len = usize::from(u16_at(bytes, 10)?);
        let entry = |i: usize| {
            let at = HEADER + i * ENTRY;
            Some((u16_at(bytes, at)?, u32_at(bytes, at + 2)? as usize))
        };
        let items = (0..items_len)
            .map(|i| {
                let ((id, start), (_, end)) = (entry(i)?, entry(i + 1)?);
                Some((id, bytes.get(start..end)?.to_vec()))
            })
            .collect::<Option<BTreeMap<_, _>>>()?;
        // Aliases count on items being in number order, which is how Chromium writes them.
        if items.len() != items_len || !(1..items_len).all(|i| entry(i - 1) < entry(i)) {
            return None;
        }
        let aliases_at = HEADER + (items_len + 1) * ENTRY;
        let aliases = (0..aliases_len)
            .map(|i| {
                let at = aliases_at + i * ALIAS;
                Some((u16_at(bytes, at)?, u16_at(bytes, at + 2)?))
            })
            .collect::<Option<_>>()?;
        Some(Self {
            encoding: u32_at(bytes, 4)?,
            items,
            aliases,
        })
    }

    /// The file's bytes, or `None` if it has outgrown the format.
    pub fn write(&self) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes.extend(VERSION.to_le_bytes());
        bytes.extend(self.encoding.to_le_bytes());
        bytes.extend(u16::try_from(self.items.len()).ok()?.to_le_bytes());
        bytes.extend(u16::try_from(self.aliases.len()).ok()?.to_le_bytes());

        let mut offset = HEADER + (self.items.len() + 1) * ENTRY + self.aliases.len() * ALIAS;
        for (id, item) in &self.items {
            bytes.extend(id.to_le_bytes());
            bytes.extend(u32::try_from(offset).ok()?.to_le_bytes());
            offset += item.len();
        }
        bytes.extend(0u16.to_le_bytes());
        bytes.extend(u32::try_from(offset).ok()?.to_le_bytes());
        for (id, index) in &self.aliases {
            bytes.extend(id.to_le_bytes());
            bytes.extend(index.to_le_bytes());
        }
        for item in self.items.values() {
            bytes.extend(item);
        }
        Some(bytes)
    }
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Pak {
        Pak {
            encoding: 1,
            items: [(3, b"three".to_vec()), (9, Vec::new()), (12, b"x".to_vec())].into(),
            aliases: vec![(20, 0), (21, 2)],
        }
    }

    #[test]
    fn writes_what_it_reads() {
        let bytes = sample().write().unwrap();
        let pak = Pak::read(&bytes).unwrap();
        assert_eq!(pak.items, sample().items);
        assert_eq!(pak.aliases, sample().aliases);
        assert_eq!(pak.write().unwrap(), bytes);
    }

    #[test]
    fn items_can_change_size() {
        let mut pak = sample();
        pak.items.insert(3, b"something longer".to_vec());
        let pak = Pak::read(&pak.write().unwrap()).unwrap();
        assert_eq!(pak.items[&3], b"something longer");
        assert_eq!(pak.items[&12], b"x");
    }

    #[test]
    fn rejects_damaged_files() {
        let bytes = sample().write().unwrap();
        assert!(Pak::read(&bytes[..bytes.len() - 1]).is_none());
        assert!(Pak::read(&bytes[1..]).is_none());
        assert!(Pak::read(b"").is_none());
    }
}
