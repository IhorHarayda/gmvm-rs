#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::{Error, Result};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

pub(crate) struct Archive<'a> {
    data: &'a [u8],
    chunks: BTreeMap<[u8; 4], Range<usize>>,
}

impl<'a> Archive<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(data, 0, data.len())?;
        if cursor.take(4)? != b"FORM" {
            return Err(Error::new("expected a GameMaker FORM archive"));
        }
        let length = cursor.uint()? as usize;
        let end = 8usize
            .checked_add(length)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| Error::new("truncated FORM archive"))?;
        let mut reader = Cursor::new(data, 8, end)?;
        let mut chunks = BTreeMap::new();
        while reader.remaining() > 0 {
            let tag: [u8; 4] = reader.take(4)?.try_into().unwrap();
            let length = reader.uint()? as usize;
            let start = reader.position();
            reader.take(length)?;
            if chunks.insert(tag, start..reader.position()).is_some() {
                return Err(Error::new(format!(
                    "duplicate chunk {}",
                    String::from_utf8_lossy(&tag)
                )));
            }
        }
        Ok(Self { data, chunks })
    }

    /// Parse a streaming prefix of a GameMaker `FORM` archive (e.g., all chunks before `AUDO`),
    /// allowing `data.win` to be loaded without holding the huge 80-125 MB `AUDO` chunk in RAM!
    pub fn parse_prefix(data: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(data, 0, data.len())?;
        if cursor.take(4)? != b"FORM" {
            return Err(Error::new("expected a GameMaker FORM archive"));
        }
        let _declared_len = cursor.uint()? as usize;
        let mut reader = Cursor::new(data, 8, data.len())?;
        let mut chunks = BTreeMap::new();
        while reader.remaining() >= 8 {
            let tag: [u8; 4] = reader.take(4)?.try_into().unwrap();
            let length = reader.uint()? as usize;
            if length > reader.remaining() {
                break;
            }
            let start = reader.position();
            reader.take(length)?;
            if chunks.insert(tag, start..reader.position()).is_some() {
                return Err(Error::new(format!(
                    "duplicate chunk {}",
                    String::from_utf8_lossy(&tag)
                )));
            }
        }
        Ok(Self { data, chunks })
    }

    pub fn range(&self, tag: &[u8; 4]) -> Option<Range<usize>> {
        self.chunks.get(tag).cloned()
    }

    pub fn has(&self, tag: &[u8; 4]) -> bool {
        self.chunks.contains_key(tag)
    }

    pub fn chunks(&self) -> impl Iterator<Item = (&[u8; 4], usize)> + '_ {
        self.chunks.iter().map(|(tag, range)| (tag, range.len()))
    }

    pub fn open(&self, tag: &[u8; 4]) -> Result<Cursor<'a>> {
        let range = self
            .range(tag)
            .ok_or_else(|| Error::new(format!("missing {} chunk", String::from_utf8_lossy(tag))))?;
        Cursor::new(self.data, range.start, range.end)
    }

    pub fn at(&self, tag: &[u8; 4], offset: usize) -> Result<Cursor<'a>> {
        let range = self
            .range(tag)
            .ok_or_else(|| Error::new(format!("missing {} chunk", String::from_utf8_lossy(tag))))?;
        if offset < range.start || offset > range.end {
            return Err(Error::new(format!(
                "pointer {offset:#x} outside {}",
                String::from_utf8_lossy(tag)
            )));
        }
        Cursor::new(self.data, offset, range.end)
    }

    pub fn list(&self, tag: &[u8; 4]) -> Result<Vec<usize>> {
        match self.range(tag) {
            Some(range) if !range.is_empty() => self.open(tag)?.pointers(),
            _ => Ok(Vec::new()),
        }
    }

    pub fn string(&self, text_pointer: usize) -> Result<Arc<str>> {
        if text_pointer == 0 {
            return Ok(Arc::from(""));
        }
        let record = text_pointer
            .checked_sub(4)
            .ok_or_else(|| Error::new("invalid STRG pointer"))?;
        self.string_record(record)
    }

    pub fn string_record(&self, pointer: usize) -> Result<Arc<str>> {
        let mut reader = self.at(b"STRG", pointer)?;
        let size = reader.uint()? as usize;
        let bytes = reader.take(size)?;
        Ok(String::from_utf8_lossy(bytes).as_ref().into())
    }
}

#[derive(Clone)]
pub(crate) struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8], pos: usize, end: usize) -> Result<Self> {
        if end > data.len() || pos > end {
            return Err(Error::new(format!("invalid byte range {pos:#x}..{end:#x}")));
        }
        Ok(Self { data, pos, end })
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.end - self.pos
    }

    pub fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        if count > self.remaining() {
            return Err(Error::new(format!(
                "truncated data at {:#x} (need {count} bytes, have {})",
                self.pos,
                self.remaining()
            )));
        }
        let start = self.pos;
        self.pos += count;
        Ok(&self.data[start..self.pos])
    }

    pub fn skip(&mut self, count: usize) -> Result<()> {
        self.take(count)?;
        Ok(())
    }

    pub fn bounded(&self, count: usize) -> Result<Self> {
        if count > self.remaining() {
            return Err(Error::new(format!(
                "record at {:#x} exceeds its chunk",
                self.pos
            )));
        }
        Self::new(self.data, self.pos, self.pos + count)
    }

    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub fn half(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    pub fn uint(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }

    pub fn int(&mut self) -> Result<i32> {
        Ok(self.uint()? as i32)
    }

    pub fn long(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }

    pub fn single(&mut self) -> Result<f64> {
        Ok(f32::from_bits(self.uint()?) as f64)
    }

    pub fn pointer(&mut self) -> Result<usize> {
        Ok(self.uint()? as usize)
    }

    pub fn count(&mut self, item_size: usize) -> Result<usize> {
        let count = self.uint()? as usize;
        if count > self.remaining() / item_size {
            return Err(Error::new(format!(
                "list of {count} items exceeds its chunk"
            )));
        }
        Ok(count)
    }

    pub fn pointers(&mut self) -> Result<Vec<usize>> {
        let count = self.count(4)?;
        (0..count).map(|_| self.pointer()).collect()
    }
}
