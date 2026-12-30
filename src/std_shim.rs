//! Zero-overhead `#![no_std]` + `alloc` `std` facade for bare-metal Xbox 360 PowerPC!
//!
//! Allows the entire `gmvm-rs-xbox360` GameMaker VM codebase to compile cleanly under
//! `#![no_std]` on `powerpc-xbox360` without rewriting every `std::` import.

#![cfg(target_os = "none")]
#![allow(dead_code, unused_imports)]

pub use alloc::{borrow, boxed, format, rc, string, vec};
pub use core::{
    any, array, cell, cmp, convert, default, error, f32, f64, fmt, hash, hint, iter, marker, mem,
    num, ops, option, panic, pin, ptr, result, slice, str,
};

pub mod collections {
    pub use alloc::collections::{btree_map, btree_set, BTreeMap, BTreeSet, BinaryHeap, VecDeque};
    pub use hashbrown::{hash_map, hash_set, HashMap, HashSet};
}

pub mod ffi {
    use alloc::borrow::{Cow, ToOwned};
    use alloc::string::{String, ToString};
    use core::fmt;
    use core::ops::Deref;

    #[repr(transparent)]
    #[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct OsStr {
        inner: str,
    }

    impl OsStr {
        pub fn new<S: AsRef<str> + ?Sized>(s: &S) -> &OsStr {
            unsafe { &*(s.as_ref() as *const str as *const OsStr) }
        }
        pub fn to_str(&self) -> Option<&str> {
            Some(&self.inner)
        }
        pub fn to_string_lossy(&self) -> Cow<'_, str> {
            Cow::Borrowed(&self.inner)
        }
        pub fn to_os_string(&self) -> OsString {
            OsString {
                inner: self.inner.to_string(),
            }
        }
        pub fn is_empty(&self) -> bool {
            self.inner.is_empty()
        }
    }

    impl fmt::Debug for OsStr {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt::Debug::fmt(&self.inner, f)
        }
    }
    impl AsRef<OsStr> for OsStr {
        fn as_ref(&self) -> &OsStr {
            self
        }
    }
    impl AsRef<OsStr> for str {
        fn as_ref(&self) -> &OsStr {
            OsStr::new(self)
        }
    }
    impl AsRef<OsStr> for String {
        fn as_ref(&self) -> &OsStr {
            OsStr::new(self.as_str())
        }
    }
    impl AsRef<crate::std::path::Path> for OsStr {
        fn as_ref(&self) -> &crate::std::path::Path {
            crate::std::path::Path::new(&self.inner)
        }
    }
    impl ToOwned for OsStr {
        type Owned = OsString;
        fn to_owned(&self) -> OsString {
            self.to_os_string()
        }
    }
    impl PartialEq<str> for OsStr {
        fn eq(&self, other: &str) -> bool {
            &self.inner == other
        }
    }
    impl PartialEq<&str> for OsStr {
        fn eq(&self, other: &&str) -> bool {
            &self.inner == *other
        }
    }

    #[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct OsString {
        inner: String,
    }

    impl OsString {
        pub fn as_os_str(&self) -> &OsStr {
            OsStr::new(self.inner.as_str())
        }
    }
    impl core::borrow::Borrow<OsStr> for OsString {
        fn borrow(&self) -> &OsStr {
            self.as_os_str()
        }
    }
    impl Deref for OsString {
        type Target = OsStr;
        fn deref(&self) -> &OsStr {
            self.as_os_str()
        }
    }
    impl AsRef<OsStr> for OsString {
        fn as_ref(&self) -> &OsStr {
            self.as_os_str()
        }
    }
    impl AsRef<crate::std::path::Path> for OsString {
        fn as_ref(&self) -> &crate::std::path::Path {
            crate::std::path::Path::new(self.inner.as_str())
        }
    }
    impl fmt::Debug for OsString {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt::Debug::fmt(&self.inner, f)
        }
    }
}

pub mod sync {
    pub use alloc::sync::{Arc, Weak};
    pub use core::sync::atomic;

    use core::cell::UnsafeCell;
    use core::fmt;
    use core::ops::{Deref, DerefMut};
    use core::sync::atomic::{AtomicBool, Ordering};

    pub struct PoisonError<T>(T);
    impl<T> PoisonError<T> {
        pub fn into_inner(self) -> T {
            self.0
        }
    }
    impl<T> fmt::Debug for PoisonError<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("PoisonError(..)")
        }
    }
    impl<T> fmt::Display for PoisonError<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("poisoned lock")
        }
    }
    pub type LockResult<T> = core::result::Result<T, PoisonError<T>>;

    pub struct Mutex<T: ?Sized> {
        locked: AtomicBool,
        data: UnsafeCell<T>,
    }
    unsafe impl<T: ?Sized + Send> Send for Mutex<T> {}
    unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}

    impl<T> Mutex<T> {
        pub const fn new(val: T) -> Self {
            Self {
                locked: AtomicBool::new(false),
                data: UnsafeCell::new(val),
            }
        }
        pub fn lock(&self) -> LockResult<MutexGuard<'_, T>> {
            while self.locked.swap(true, Ordering::Acquire) {
                core::hint::spin_loop();
            }
            Ok(MutexGuard { lock: self })
        }
        pub fn into_inner(self) -> LockResult<T> {
            Ok(self.data.into_inner())
        }
    }
    impl<T: Default> Default for Mutex<T> {
        fn default() -> Self {
            Self::new(T::default())
        }
    }
    impl<T: fmt::Debug> fmt::Debug for Mutex<T> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("Mutex(..)")
        }
    }

    pub struct MutexGuard<'a, T: ?Sized> {
        lock: &'a Mutex<T>,
    }
    impl<T: ?Sized> Deref for MutexGuard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            unsafe { &*self.lock.data.get() }
        }
    }
    impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            unsafe { &mut *self.lock.data.get() }
        }
    }
    impl<T: ?Sized> Drop for MutexGuard<'_, T> {
        fn drop(&mut self) {
            self.lock.locked.store(false, Ordering::Release);
        }
    }

    pub struct RwLock<T: ?Sized> {
        data: UnsafeCell<T>,
    }
    unsafe impl<T: ?Sized + Send> Send for RwLock<T> {}
    unsafe impl<T: ?Sized + Send + Sync> Sync for RwLock<T> {}

    impl<T> RwLock<T> {
        pub const fn new(val: T) -> Self {
            Self {
                data: UnsafeCell::new(val),
            }
        }
        pub fn read(&self) -> LockResult<RwLockReadGuard<'_, T>> {
            Ok(RwLockReadGuard {
                data: unsafe { &*self.data.get() },
            })
        }
        pub fn write(&self) -> LockResult<RwLockWriteGuard<'_, T>> {
            Ok(RwLockWriteGuard {
                data: unsafe { &mut *self.data.get() },
            })
        }
    }

    pub struct RwLockReadGuard<'a, T: ?Sized> {
        data: &'a T,
    }
    impl<T: ?Sized> Deref for RwLockReadGuard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            self.data
        }
    }

    pub struct RwLockWriteGuard<'a, T: ?Sized> {
        data: &'a mut T,
    }
    impl<T: ?Sized> Deref for RwLockWriteGuard<'_, T> {
        type Target = T;
        fn deref(&self) -> &T {
            self.data
        }
    }
    impl<T: ?Sized> DerefMut for RwLockWriteGuard<'_, T> {
        fn deref_mut(&mut self) -> &mut T {
            self.data
        }
    }

    pub struct OnceLock<T> {
        init: AtomicBool,
        data: UnsafeCell<Option<T>>,
    }
    unsafe impl<T: Send> Send for OnceLock<T> {}
    unsafe impl<T: Send + Sync> Sync for OnceLock<T> {}

    impl<T> OnceLock<T> {
        pub const fn new() -> Self {
            Self {
                init: AtomicBool::new(false),
                data: UnsafeCell::new(None),
            }
        }
        pub fn get(&self) -> Option<&T> {
            if self.init.load(Ordering::Acquire) {
                unsafe { (*self.data.get()).as_ref() }
            } else {
                None
            }
        }
        pub fn get_or_init<F: FnOnce() -> T>(&self, f: F) -> &T {
            if !self.init.load(Ordering::Acquire) {
                let val = f();
                unsafe {
                    *self.data.get() = Some(val);
                }
                self.init.store(true, Ordering::Release);
            }
            unsafe { (*self.data.get()).as_ref().unwrap() }
        }
        pub fn take(&mut self) -> Option<T> {
            self.init.store(false, Ordering::Release);
            self.data.get_mut().take()
        }
    }
}

pub mod io {
    use alloc::string::{String, ToString};
    use alloc::vec;
    use alloc::vec::Vec;
    use core::fmt;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ErrorKind {
        NotFound,
        PermissionDenied,
        InvalidInput,
        InvalidData,
        UnexpectedEof,
        Unsupported,
        Other,
    }

    #[derive(Debug, Clone)]
    pub struct Error {
        kind: ErrorKind,
        msg: String,
    }

    impl Error {
        pub fn new<E: fmt::Display>(kind: ErrorKind, error: E) -> Self {
            Self {
                kind,
                msg: error.to_string(),
            }
        }
        pub fn kind(&self) -> ErrorKind {
            self.kind
        }
    }

    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.msg)
        }
    }
    impl core::error::Error for Error {}

    pub type Result<T> = core::result::Result<T, Error>;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SeekFrom {
        Start(u64),
        End(i64),
        Current(i64),
    }

    pub trait Read {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize>;
        fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<()> {
            while !buf.is_empty() {
                let n = self.read(buf)?;
                if n == 0 {
                    return Err(Error::new(ErrorKind::UnexpectedEof, "unexpected EOF"));
                }
                buf = &mut buf[n..];
            }
            Ok(())
        }
        fn read_to_end(&mut self, buf: &mut Vec<u8>) -> Result<usize> {
            let start = buf.len();
            let mut tmp = [0u8; 4096];
            loop {
                let n = self.read(&mut tmp)?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
            }
            Ok(buf.len() - start)
        }
    }

    impl Read for &[u8] {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            let n = buf.len().min(self.len());
            buf[..n].copy_from_slice(&self[..n]);
            *self = &self[n..];
            Ok(n)
        }
    }
    impl<R: Read + ?Sized> Read for &mut R {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            (**self).read(buf)
        }
    }

    pub trait Write {
        fn write(&mut self, buf: &[u8]) -> Result<usize>;
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
        fn write_all(&mut self, mut buf: &[u8]) -> Result<()> {
            while !buf.is_empty() {
                let n = self.write(buf)?;
                if n == 0 {
                    return Err(Error::new(ErrorKind::Other, "write zero"));
                }
                buf = &buf[n..];
            }
            Ok(())
        }
    }

    impl Write for Vec<u8> {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            self.extend_from_slice(buf);
            Ok(buf.len())
        }
    }
    impl<W: Write + ?Sized> Write for &mut W {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            (**self).write(buf)
        }
        fn flush(&mut self) -> Result<()> {
            (**self).flush()
        }
    }

    pub trait Seek {
        fn seek(&mut self, pos: SeekFrom) -> Result<u64>;
    }
    impl<S: Seek + ?Sized> Seek for &mut S {
        fn seek(&mut self, pos: SeekFrom) -> Result<u64> {
            (**self).seek(pos)
        }
    }

    pub trait BufRead: Read {
        fn fill_buf(&mut self) -> Result<&[u8]>;
        fn consume(&mut self, amt: usize);
        fn read_until(&mut self, byte: u8, buf: &mut Vec<u8>) -> Result<usize> {
            let mut total = 0;
            loop {
                let available = self.fill_buf()?;
                if available.is_empty() {
                    return Ok(total);
                }
                if let Some(pos) = available.iter().position(|&b| b == byte) {
                    buf.extend_from_slice(&available[..=pos]);
                    let used = pos + 1;
                    self.consume(used);
                    return Ok(total + used);
                }
                let len = available.len();
                buf.extend_from_slice(available);
                self.consume(len);
                total += len;
            }
        }
        fn read_line(&mut self, buf: &mut String) -> Result<usize> {
            let mut bytes = Vec::new();
            let n = self.read_until(b'\n', &mut bytes)?;
            let s = String::from_utf8(bytes)
                .map_err(|_| Error::new(ErrorKind::InvalidData, "invalid UTF-8 line"))?;
            buf.push_str(&s);
            Ok(n)
        }
    }

    pub struct Cursor<T> {
        inner: T,
        pos: u64,
    }
    impl<T> Cursor<T> {
        pub const fn new(inner: T) -> Self {
            Self { inner, pos: 0 }
        }
        pub fn position(&self) -> u64 {
            self.pos
        }
        pub fn set_position(&mut self, pos: u64) {
            self.pos = pos;
        }
        pub fn get_ref(&self) -> &T {
            &self.inner
        }
        pub fn into_inner(self) -> T {
            self.inner
        }
    }
    impl<T: AsRef<[u8]>> Read for Cursor<T> {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            let data = self.inner.as_ref();
            let start = (self.pos as usize).min(data.len());
            let rem = &data[start..];
            let n = buf.len().min(rem.len());
            buf[..n].copy_from_slice(&rem[..n]);
            self.pos += n as u64;
            Ok(n)
        }
    }
    impl<T: AsRef<[u8]>> BufRead for Cursor<T> {
        fn fill_buf(&mut self) -> Result<&[u8]> {
            let data = self.inner.as_ref();
            let start = (self.pos as usize).min(data.len());
            Ok(&data[start..])
        }
        fn consume(&mut self, amt: usize) {
            self.pos = self.pos.saturating_add(amt as u64);
        }
    }
    impl<T: AsRef<[u8]>> Seek for Cursor<T> {
        fn seek(&mut self, style: SeekFrom) -> Result<u64> {
            let len = self.inner.as_ref().len() as i64;
            let next = match style {
                SeekFrom::Start(n) => n as i64,
                SeekFrom::End(d) => len.saturating_add(d),
                SeekFrom::Current(d) => (self.pos as i64).saturating_add(d),
            };
            if next < 0 {
                return Err(Error::new(ErrorKind::InvalidInput, "negative seek"));
            }
            self.pos = next as u64;
            Ok(self.pos)
        }
    }

    pub struct BufReader<R> {
        inner: R,
        buf: Vec<u8>,
        pos: usize,
        cap: usize,
    }
    impl<R: Read> BufReader<R> {
        pub fn new(inner: R) -> Self {
            Self {
                inner,
                buf: vec![0u8; 4096],
                pos: 0,
                cap: 0,
            }
        }
    }
    impl<R: Read> Read for BufReader<R> {
        fn read(&mut self, out: &mut [u8]) -> Result<usize> {
            let avail = self.fill_buf()?;
            let n = out.len().min(avail.len());
            out[..n].copy_from_slice(&avail[..n]);
            self.consume(n);
            Ok(n)
        }
    }
    impl<R: Read> BufRead for BufReader<R> {
        fn fill_buf(&mut self) -> Result<&[u8]> {
            if self.pos >= self.cap {
                self.cap = self.inner.read(&mut self.buf)?;
                self.pos = 0;
            }
            Ok(&self.buf[self.pos..self.cap])
        }
        fn consume(&mut self, amt: usize) {
            self.pos = (self.pos + amt).min(self.cap);
        }
    }
}

pub mod path {
    use alloc::borrow::{Cow, ToOwned};
    use alloc::string::{String, ToString};
    use alloc::vec::Vec;
    use core::borrow::Borrow;
    use core::fmt;
    use core::ops::Deref;

    use crate::std::ffi::OsStr;
    pub const MAIN_SEPARATOR: char = '/';

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Component<'a> {
        RootDir,
        CurDir,
        ParentDir,
        Normal(&'a OsStr),
    }

    #[repr(transparent)]
    #[derive(PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Path {
        inner: str,
    }

    impl Path {
        pub fn new<S: AsRef<str> + ?Sized>(s: &S) -> &Path {
            unsafe { &*(s.as_ref() as *const str as *const Path) }
        }
        pub fn as_str(&self) -> &str {
            &self.inner
        }
        pub fn as_os_str(&self) -> &OsStr {
            OsStr::new(&self.inner)
        }
        pub fn to_str(&self) -> Option<&str> {
            Some(&self.inner)
        }
        pub fn to_string_lossy(&self) -> Cow<'_, str> {
            Cow::Borrowed(&self.inner)
        }
        pub fn to_path_buf(&self) -> PathBuf {
            PathBuf {
                inner: self.inner.to_string(),
            }
        }
        pub fn is_absolute(&self) -> bool {
            self.inner.starts_with('/')
        }
        pub fn is_symlink(&self) -> bool {
            false
        }
        pub fn is_file(&self) -> bool {
            crate::vfs::is_file(self)
        }
        pub fn is_dir(&self) -> bool {
            crate::vfs::is_dir(self)
        }
        pub fn exists(&self) -> bool {
            crate::vfs::exists(self)
        }
        pub fn parent(&self) -> Option<&Path> {
            let trimmed = self.inner.trim_end_matches('/');
            if trimmed.is_empty() {
                return None;
            }
            match trimmed.rfind('/') {
                Some(0) => Some(Path::new("/")),
                Some(idx) => Some(Path::new(&trimmed[..idx])),
                None => Some(Path::new("")),
            }
        }
        pub fn file_name(&self) -> Option<&OsStr> {
            let trimmed = self.inner.trim_end_matches('/');
            if trimmed.is_empty() {
                return None;
            }
            let name = match trimmed.rfind('/') {
                Some(idx) => &trimmed[idx + 1..],
                None => trimmed,
            };
            if name.is_empty() || name == "." || name == ".." {
                None
            } else {
                Some(OsStr::new(name))
            }
        }
        pub fn file_stem(&self) -> Option<&OsStr> {
            let name = self.file_name()?.to_str()?;
            match name.rfind('.') {
                Some(0) | None => Some(OsStr::new(name)),
                Some(idx) => Some(OsStr::new(&name[..idx])),
            }
        }
        pub fn extension(&self) -> Option<&OsStr> {
            let name = self.file_name()?.to_str()?;
            match name.rfind('.') {
                Some(0) | None => None,
                Some(idx) => Some(OsStr::new(&name[idx + 1..])),
            }
        }
        pub fn with_extension<S: AsRef<OsStr>>(&self, ext: S) -> PathBuf {
            let ext_s = ext.as_ref().to_str().unwrap_or("");
            let base = match self.inner.rfind('.') {
                Some(dot) if self.inner[dot..].find('/').is_none() => &self.inner[..dot],
                _ => &self.inner,
            };
            let mut s = base.to_string();
            if !ext_s.is_empty() {
                s.push('.');
                s.push_str(ext_s);
            }
            PathBuf { inner: s }
        }
        pub fn join<P: AsRef<Path>>(&self, path: P) -> PathBuf {
            let mut pb = self.to_path_buf();
            pb.push(path);
            pb
        }
        pub fn starts_with<P: AsRef<Path>>(&self, base: P) -> bool {
            let b = base.as_ref().inner.trim_matches('/');
            if b.is_empty() {
                return true;
            }
            let s = self.inner.trim_matches('/');
            s == b || (s.starts_with(b) && s.as_bytes().get(b.len()) == Some(&b'/'))
        }
        pub fn components(&self) -> alloc::vec::IntoIter<Component<'_>> {
            let mut out = Vec::new();
            let s = &self.inner;
            if s.starts_with('/') {
                out.push(Component::RootDir);
            }
            for part in s.split('/') {
                match part {
                    "" => {}
                    "." => out.push(Component::CurDir),
                    ".." => out.push(Component::ParentDir),
                    other => out.push(Component::Normal(OsStr::new(other))),
                }
            }
            out.into_iter()
        }
        pub fn display(&self) -> &str {
            &self.inner
        }
    }

    impl fmt::Debug for Path {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt::Debug::fmt(&self.inner, f)
        }
    }
    impl AsRef<Path> for Path {
        fn as_ref(&self) -> &Path {
            self
        }
    }
    impl AsRef<Path> for str {
        fn as_ref(&self) -> &Path {
            Path::new(self)
        }
    }
    impl AsRef<Path> for String {
        fn as_ref(&self) -> &Path {
            Path::new(self.as_str())
        }
    }
    impl ToOwned for Path {
        type Owned = PathBuf;
        fn to_owned(&self) -> PathBuf {
            self.to_path_buf()
        }
    }

    #[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct PathBuf {
        inner: String,
    }

    impl PathBuf {
        pub const fn new() -> Self {
            Self {
                inner: String::new(),
            }
        }
        pub fn push<P: AsRef<Path>>(&mut self, path: P) {
            let other = &path.as_ref().inner;
            if other.starts_with('/') {
                self.inner.clear();
                self.inner.push_str(other);
                return;
            }
            if other.is_empty() {
                return;
            }
            if !self.inner.is_empty() && !self.inner.ends_with('/') {
                self.inner.push('/');
            }
            self.inner.push_str(other);
        }
        pub fn as_path(&self) -> &Path {
            Path::new(self.inner.as_str())
        }
    }

    impl Deref for PathBuf {
        type Target = Path;
        fn deref(&self) -> &Path {
            self.as_path()
        }
    }
    impl AsRef<Path> for PathBuf {
        fn as_ref(&self) -> &Path {
            self.as_path()
        }
    }
    impl Borrow<Path> for PathBuf {
        fn borrow(&self) -> &Path {
            self.as_path()
        }
    }
    impl From<&str> for PathBuf {
        fn from(s: &str) -> Self {
            Self {
                inner: s.to_string(),
            }
        }
    }
    impl From<&String> for PathBuf {
        fn from(s: &String) -> Self {
            Self { inner: s.clone() }
        }
    }
    impl From<String> for PathBuf {
        fn from(s: String) -> Self {
            Self { inner: s }
        }
    }
    impl From<&Path> for PathBuf {
        fn from(p: &Path) -> Self {
            p.to_path_buf()
        }
    }
    impl PartialEq<Path> for PathBuf {
        fn eq(&self, other: &Path) -> bool {
            self.inner == other.inner
        }
    }
    impl PartialEq<&Path> for PathBuf {
        fn eq(&self, other: &&Path) -> bool {
            self.inner == other.inner
        }
    }
    impl fmt::Debug for PathBuf {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            fmt::Debug::fmt(&self.inner, f)
        }
    }
}

pub mod env {
    use crate::std::ffi::OsStr;
    use alloc::string::String;
    pub fn var<K: AsRef<OsStr>>(_key: K) -> core::result::Result<String, ()> {
        Err(())
    }
    pub fn var_os<K: AsRef<OsStr>>(_key: K) -> Option<String> {
        None
    }
}

pub mod time {
    pub use core::time::Duration;
}
