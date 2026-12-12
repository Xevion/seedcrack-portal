//! A reader for the gzip-compressed NBT of structure templates.

use std::io::Read;

use flate2::read::GzDecoder;

use crate::biome::data::{DataError, malformed};

/// One NBT tag. Compounds keep their entries in file order.
#[derive(Debug, Clone, PartialEq)]
pub enum Nbt {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(Vec<Self>),
    Compound(Vec<(String, Self)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Nbt {
    /// The entry of a compound.
    pub fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Compound(entries) => entries
                .iter()
                .find_map(|(name, value)| (name == key).then_some(value)),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    /// Any integer tag up to int width.
    pub fn as_i32(&self) -> Option<i32> {
        match *self {
            Self::Byte(value) => Some(i32::from(value)),
            Self::Short(value) => Some(i32::from(value)),
            Self::Int(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Self]> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }
}

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], DataError> {
        let end = self
            .at
            .checked_add(count)
            .filter(|&end| end <= self.data.len())
            .ok_or_else(|| malformed("NBT ends early"))?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DataError> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn length(&mut self) -> Result<usize, DataError> {
        usize::try_from(i32::from_be_bytes(self.array()?)).map_err(|_| malformed("NBT length"))
    }

    fn text(&mut self) -> Result<String, DataError> {
        let length = usize::from(u16::from_be_bytes(self.array()?));
        // Modified UTF-8 only differs from UTF-8 for NUL and supplementary characters.
        Ok(String::from_utf8_lossy(self.take(length)?).into_owned())
    }

    fn payload(&mut self, tag: u8, depth: u32) -> Result<Nbt, DataError> {
        if depth > 64 {
            return Err(malformed("NBT nests too deeply"));
        }
        Ok(match tag {
            1 => Nbt::Byte(i8::from_be_bytes(self.array()?)),
            2 => Nbt::Short(i16::from_be_bytes(self.array()?)),
            3 => Nbt::Int(i32::from_be_bytes(self.array()?)),
            4 => Nbt::Long(i64::from_be_bytes(self.array()?)),
            5 => Nbt::Float(f32::from_be_bytes(self.array()?)),
            6 => Nbt::Double(f64::from_be_bytes(self.array()?)),
            7 => {
                let count = self.length()?;
                Nbt::ByteArray(self.take(count)?.iter().map(|&b| b as i8).collect())
            }
            8 => Nbt::String(self.text()?),
            9 => {
                let element = u8::from_be_bytes(self.array()?);
                let count = self.length()?;
                let mut items = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    items.push(self.payload(element, depth + 1)?);
                }
                Nbt::List(items)
            }
            10 => {
                let mut entries = Vec::new();
                loop {
                    let tag = u8::from_be_bytes(self.array()?);
                    if tag == 0 {
                        break;
                    }
                    let name = self.text()?;
                    entries.push((name, self.payload(tag, depth + 1)?));
                }
                Nbt::Compound(entries)
            }
            11 => {
                let count = self.length()?;
                let mut values = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    values.push(i32::from_be_bytes(self.array()?));
                }
                Nbt::IntArray(values)
            }
            12 => {
                let count = self.length()?;
                let mut values = Vec::with_capacity(count.min(4096));
                for _ in 0..count {
                    values.push(i64::from_be_bytes(self.array()?));
                }
                Nbt::LongArray(values)
            }
            other => return Err(malformed(format!("NBT tag type {other}"))),
        })
    }
}

/// The root compound of a gzip-compressed NBT file.
pub fn parse_gzip(bytes: &[u8]) -> Result<Nbt, DataError> {
    let mut raw = Vec::new();
    GzDecoder::new(bytes)
        .read_to_end(&mut raw)
        .map_err(|error| malformed(format!("template is not gzip: {error}")))?;
    let mut cursor = Cursor { data: &raw, at: 0 };
    let tag = u8::from_be_bytes(cursor.array()?);
    if tag != 10 {
        return Err(malformed("NBT root is not a compound"));
    }
    cursor.text()?;
    cursor.payload(tag, 0)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use assert2::assert;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    #[test]
    fn reads_nested_compounds_and_lists() {
        let mut raw = vec![10, 0, 0];
        raw.extend([
            9, 0, 4, b's', b'i', b'z', b'e', 3, 0, 0, 0, 2, 0, 0, 0, 7, 0, 0, 0, 9,
        ]);
        raw.extend([10, 0, 1, b'n', 8, 0, 1, b'k', 0, 2, b'h', b'i', 0, 0]);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&raw).unwrap();
        let root = parse_gzip(&encoder.finish().unwrap()).unwrap();
        let size = root.get("size").and_then(Nbt::as_list).unwrap();
        assert!(
            size.iter()
                .map(|tag| tag.as_i32().unwrap())
                .collect::<Vec<_>>()
                == [7, 9]
        );
        assert!(root.get("n").and_then(|n| n.get("k")).and_then(Nbt::as_str) == Some("hi"));
    }
}
