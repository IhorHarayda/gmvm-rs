//! Pure-Rust `#![no_std] + alloc` Ogg Vorbis streaming decoder (vendored `ogg` + `lewton`).
#![allow(dead_code, unused_imports)]

pub mod le_io {
    use crate::std::io::{self, Read};
    pub struct LittleEndian;
    pub trait ReadBytesExt: Read {
        fn read_u8(&mut self) -> io::Result<u8> {
            let mut b = [0u8; 1];
            self.read_exact(&mut b)?;
            Ok(b[0])
        }
        fn read_u16<T>(&mut self) -> io::Result<u16> {
            let mut b = [0u8; 2];
            self.read_exact(&mut b)?;
            Ok(u16::from_le_bytes(b))
        }
        fn read_i16<T>(&mut self) -> io::Result<i16> {
            let mut b = [0u8; 2];
            self.read_exact(&mut b)?;
            Ok(i16::from_le_bytes(b))
        }
        fn read_u32<T>(&mut self) -> io::Result<u32> {
            let mut b = [0u8; 4];
            self.read_exact(&mut b)?;
            Ok(u32::from_le_bytes(b))
        }
        fn read_i32<T>(&mut self) -> io::Result<i32> {
            let mut b = [0u8; 4];
            self.read_exact(&mut b)?;
            Ok(i32::from_le_bytes(b))
        }
        fn read_u64<T>(&mut self) -> io::Result<u64> {
            let mut b = [0u8; 8];
            self.read_exact(&mut b)?;
            Ok(u64::from_le_bytes(b))
        }
    }
    impl<R: Read + ?Sized> ReadBytesExt for R {}
}

pub mod ogg;
pub mod lewton;

pub use lewton::inside_ogg::OggStreamReader;
pub use lewton::VorbisError;
