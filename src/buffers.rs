#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::value::FxHashMap;
use crate::{Error, Result, Value};
use std::sync::Arc;

const MAX_BUFFER_SIZE: usize = 64 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Buffers {
    buffers: FxHashMap<i32, Buffer>,
    next_id: i32,
}

pub(crate) struct Buffer {
    pub bytes: Vec<u8>,
    pub position: usize,
    pub used: usize,
    pub alignment: usize,
    pub mode: i32,
}

impl Buffers {
    pub fn create(&mut self, size: usize, mode: i32, alignment: usize) -> Result<i32> {
        let alignment = alignment.max(1);
        if size > MAX_BUFFER_SIZE || !(0..=3).contains(&mode) || !alignment.is_power_of_two() || alignment > 1024 {
            return Err(Error::new(
                "invalid GameMaker buffer size, type or alignment",
            ));
        }
        self.insert(Buffer {
            bytes: vec![0; size],
            position: 0,
            used: 0,
            alignment,
            mode,
        })
    }

    pub fn loaded(&mut self, data: Vec<u8>) -> Result<i32> {
        if data.len() > MAX_BUFFER_SIZE {
            return Err(Error::new("loaded buffer is too large"));
        }
        self.insert(Buffer {
            used: data.len(),
            bytes: data,
            position: 0,
            alignment: 1,
            mode: 0,
        })
    }

    fn insert(&mut self, data: Buffer) -> Result<i32> {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| Error::new("buffer id limit exceeded"))?;
        self.buffers.insert(id, data);
        Ok(id)
    }

    pub fn exists(&self, id: i32) -> bool {
        self.buffers.contains_key(&id)
    }
    pub fn remove(&mut self, id: i32) {
        self.buffers.remove(&id);
    }

    pub fn get(&mut self, id: i32) -> Result<&mut Buffer> {
        self.buffers
            .get_mut(&id)
            .ok_or_else(|| Error::new(format!("unknown buffer {id}")))
    }
}

impl Buffer {
    pub fn seek(&mut self, origin: i32, offset: i64) -> Result<()> {
        let start = match origin {
            0 => 0,
            1 => self.position,
            2 => self.bytes.len(),
            _ => return Err(Error::new("invalid buffer seek origin")),
        };
        let position = (start as i64).saturating_add(offset).max(0) as usize;
        if position > MAX_BUFFER_SIZE {
            return Err(Error::new("buffer offset too large"));
        }
        self.position = if self.mode == 2 && !self.bytes.is_empty() {
            position % self.bytes.len()
        } else {
            position
        };
        Ok(())
    }

    fn aligned(&self) -> usize {
        (self.position + self.alignment - 1) & !(self.alignment - 1)
    }

    pub fn read(&mut self, kind: i32, at: Option<usize>) -> Result<Value> {
        let index = at.unwrap_or_else(|| self.aligned());
        let (value, size) = if matches!(kind, 11 | 13) {
            let start = if self.mode == 2 && !self.bytes.is_empty() {
                index % self.bytes.len()
            } else {
                index
            };
            let rest = self
                .bytes
                .get(start..)
                .ok_or_else(|| Error::new("buffer read outside storage"))?;
            let end = if kind == 11 {
                rest.iter().position(|b| *b == 0).unwrap_or(rest.len())
            } else {
                rest.len()
            };
            let size = if kind == 11 && end < rest.len() {
                end + 1
            } else {
                end
            };
            let value = String::from_utf8_lossy(&rest[..end]);
            (Value::Text(Arc::from(value.as_ref())), size)
        } else {
            let size = match kind {
                1 | 2 | 10 => 1,
                3 | 4 | 7 => 2,
                5 | 6 | 8 => 4,
                9 | 12 => 8,
                _ => return Err(Error::new("invalid buffer read type")),
            };
            let mut bytes = [0; 8];
            self.copy_out(index, &mut bytes[..size])?;
            let raw = u64::from_le_bytes(bytes);
            let value = match kind {
                1 | 3 => Value::Int(raw as i32),
                2 => Value::Int(i32::from(raw as i8)),
                4 => Value::Int(i32::from(raw as i16)),
                5 | 12 => Value::Long(raw as i64),
                6 => Value::Int(raw as i32),
                7 => Value::Real(f16_to_f64(raw as u16)),
                8 => Value::Real(f64::from(f32::from_bits(raw as u32))),
                9 => Value::Real(f64::from_bits(raw)),
                _ => Value::Bool(raw != 0),
            };
            (value, size)
        };
        if at.is_none() {
            self.advance(index + size);
        }
        Ok(value)
    }

    fn advance(&mut self, position: usize) {
        self.position = if self.mode == 2 && !self.bytes.is_empty() {
            position % self.bytes.len()
        } else {
            position
        };
    }

    pub fn write(&mut self, kind: i32, value: Value, at: Option<usize>) -> Result<()> {
        let index = at.unwrap_or_else(|| self.aligned());
        let size = if matches!(kind, 11 | 13) {
            let mut text = value.to_string().into_bytes();
            if kind == 11 {
                text.push(0);
            }
            self.copy_in(index, &text)?;
            text.len()
        } else {
            let (raw, size) = match kind {
                1 | 2 => (value.integer() as u64, 1),
                3 | 4 => (value.integer() as u64, 2),
                5 | 6 => (value.integer() as u64, 4),
                7 => (u64::from(f64_to_f16(value.real())), 2),
                8 => (u64::from((value.real() as f32).to_bits()), 4),
                9 => (value.real().to_bits(), 8),
                10 => (u64::from(value.truth()), 1),
                12 => (value.integer() as u64, 8),
                _ => return Err(Error::new("invalid buffer write type")),
            };
            self.copy_in(index, &raw.to_le_bytes()[..size])?;
            size
        };
        if at.is_none() {
            self.advance(index + size);
        }
        Ok(())
    }

    pub fn copy_out(&self, index: usize, out: &mut [u8]) -> Result<()> {
        if self.mode == 2 && !self.bytes.is_empty() {
            for (offset, value) in out.iter_mut().enumerate() {
                *value = self.bytes[(index % self.bytes.len() + offset) % self.bytes.len()];
            }
        } else {
            let range = index..index.saturating_add(out.len());
            out.copy_from_slice(
                self.bytes
                    .get(range)
                    .ok_or_else(|| Error::new("buffer read outside storage"))?,
            );
        }
        Ok(())
    }

    pub fn copy_in(&mut self, index: usize, data: &[u8]) -> Result<()> {
        let end = index.saturating_add(data.len());
        if end > MAX_BUFFER_SIZE {
            return Err(Error::new("buffer size limit exceeded"));
        }
        if self.mode == 1 && end > self.bytes.len() {
            self.bytes
                .resize(end.next_power_of_two().min(MAX_BUFFER_SIZE), 0);
        }
        if self.mode == 2 && !self.bytes.is_empty() {
            let size = self.bytes.len();
            for (offset, &byte) in data.iter().enumerate() {
                self.bytes[(index + offset) % size] = byte;
            }
        } else {
            self.bytes
                .get_mut(index..end)
                .ok_or_else(|| Error::new("buffer write outside storage"))?
                .copy_from_slice(data);
        }
        self.used = self.used.max(end.min(self.bytes.len()));
        Ok(())
    }

    pub fn fill(&mut self, offset: usize, kind: i32, value: &Value, size: usize) -> Result<()> {
        if size == 0 || offset >= self.bytes.len() {
            return Ok(());
        }
        let end = offset.saturating_add(size).min(self.bytes.len());
        let (raw, elem_size) = match kind {
            1 | 2 => (value.integer() as u64, 1usize),
            3 | 4 => (value.integer() as u64, 2usize),
            5 | 6 => (value.integer() as u64, 4usize),
            7 => (u64::from(f64_to_f16(value.real())), 2usize),
            8 => (u64::from((value.real() as f32).to_bits()), 4usize),
            9 => (value.real().to_bits(), 8usize),
            10 => (u64::from(value.truth()), 1usize),
            12 => (value.integer() as u64, 8usize),
            _ => (value.integer() as u64, 1usize),
        };
        let pattern = raw.to_le_bytes();
        if elem_size == 1 {
            self.bytes[offset..end].fill(pattern[0]);
        } else {
            let mut pos = offset;
            while pos + elem_size <= end {
                self.bytes[pos..pos + elem_size].copy_from_slice(&pattern[..elem_size]);
                pos += elem_size;
            }
            if pos < end {
                let rem = end - pos;
                self.bytes[pos..end].copy_from_slice(&pattern[..rem]);
            }
        }
        self.used = self.used.max(end);
        Ok(())
    }
}

fn f16_to_f64(bits: u16) -> f64 {
    let sign = if bits >> 15 == 1 { -1.0 } else { 1.0 };
    let power = ((bits >> 10) & 31) as i32;
    let significand = f64::from(bits & 1023);
    match power {
        0 => sign * significand * 2.0_f64.powi(-24),
        31 if significand == 0.0 => sign * f64::INFINITY,
        31 => f64::NAN,
        _ => sign * (1024.0 + significand) * 2.0_f64.powi(power - 25),
    }
}

fn f64_to_f16(value: f64) -> u16 {
    let bits = (value as f32).to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let frac = (bits & 0x007f_ffff) >> 13;
    if exp <= 0 {
        sign
    } else if exp >= 31 {
        sign | 0x7c00
    } else {
        sign | ((exp as u16) << 10) | (frac as u16)
    }
}
