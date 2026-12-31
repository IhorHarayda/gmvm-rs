use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use std::sync::Arc;

#[derive(Default)]
pub struct FxHasher {
    hash: u64,
}

const FX_SEED: u64 = 0x517cc1b727220a95;

impl FxHasher {
    #[inline(always)]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(FX_SEED);
    }
}

impl Hasher for FxHasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        self.hash
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let (chunk, rest) = bytes.split_at(8);
            self.add(u64::from_ne_bytes(chunk.try_into().unwrap()));
            bytes = rest;
        }
        if bytes.len() >= 4 {
            let (chunk, rest) = bytes.split_at(4);
            self.add(u64::from(u32::from_ne_bytes(chunk.try_into().unwrap())));
            bytes = rest;
        }
        if bytes.len() >= 2 {
            let (chunk, rest) = bytes.split_at(2);
            self.add(u64::from(u16::from_ne_bytes(chunk.try_into().unwrap())));
            bytes = rest;
        }
        if let Some(&b) = bytes.first() {
            self.add(u64::from(b));
        }
    }

    #[inline(always)]
    fn write_u8(&mut self, i: u8) {
        self.add(u64::from(i));
    }
    #[inline(always)]
    fn write_u16(&mut self, i: u16) {
        self.add(u64::from(i));
    }
    #[inline(always)]
    fn write_u32(&mut self, i: u32) {
        self.add(u64::from(i));
    }
    #[inline(always)]
    fn write_i32(&mut self, i: i32) {
        self.add(i as u64);
    }
    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    #[inline(always)]
    fn write_i64(&mut self, i: i64) {
        self.add(i as u64);
    }
    #[inline(always)]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
}

pub type FxBuildHasher = BuildHasherDefault<FxHasher>;
pub type FxHashMap<K, V> = HashMap<K, V, FxBuildHasher>;
pub type FxHashSet<T> = HashSet<T, FxBuildHasher>;

pub type Variables = FxHashMap<Arc<str>, Value>;
pub type Array = Rc<RefCell<Vec<Value>>>;
pub type Struct = Rc<RefCell<StructData>>;

#[derive(Clone, Debug, Default)]
pub struct StructData {
    pub fields: Variables,
    pub proto: Option<Struct>,
    pub constructor: Option<Arc<str>>,
}

impl StructData {
    pub fn with_fields(fields: Variables) -> Self {
        Self {
            fields,
            proto: None,
            constructor: None,
        }
    }

    pub fn get_inherited(&self, name: &str) -> Option<Value> {
        if let Some(value) = self.fields.get(name) {
            return Some(value.clone());
        }
        let mut cursor = self.proto.clone();
        let mut depth = 0;
        while let Some(proto) = cursor {
            if depth >= 32 {
                break;
            }
            depth += 1;
            let borrowed = proto.borrow();
            if let Some(value) = borrowed.fields.get(name) {
                return Some(value.clone());
            }
            cursor = borrowed.proto.clone();
        }
        None
    }
}

impl Deref for StructData {
    type Target = Variables;

    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        &self.fields
    }
}

impl DerefMut for StructData {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.fields
    }
}

#[derive(Clone, Debug, Default)]
pub enum Value {
    #[default]
    Undefined,
    Bool(bool),
    Int(i32),
    Long(i64),
    Real(f64),
    Text(Arc<str>),
    Array(Array),
    Struct(Struct),
    Function(usize),
    Builtin(Arc<str>),
    Method(Rc<Method>),
    Asset(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callable {
    Code(usize),
    Builtin(Arc<str>),
}

#[derive(Clone, Debug)]
pub struct Method {
    pub target: Callable,
    pub receiver: Value,
}

impl Value {
    #[inline]
    pub fn real(&self) -> f64 {
        match self {
            Self::Int(value) => f64::from(*value),
            Self::Long(value) => *value as f64,
            Self::Real(value) => *value,
            Self::Bool(value) => f64::from(u8::from(*value)),
            Self::Text(value) => value.trim().parse().unwrap_or(0.0),
            Self::Asset(value) => (value & 0x00ff_ffff) as f64,
            _ => 0.0,
        }
    }

    #[inline]
    pub fn integer(&self) -> i64 {
        match self {
            Self::Int(value) => i64::from(*value),
            Self::Long(value) => *value,
            Self::Bool(value) => i64::from(u8::from(*value)),
            Self::Real(value) => *value as i64,
            Self::Asset(value) => i64::from(value & 0x00ff_ffff),
            Self::Text(value) => value.trim().parse().unwrap_or_else(|_| self.real() as i64),
            _ => 0,
        }
    }

    #[inline]
    pub fn id(&self) -> i32 {
        self.integer() as i32
    }

    #[inline]
    pub fn selector_id(&self) -> Option<i32> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Long(value) => Some(*value as i32),
            Self::Real(value) => Some(*value as i32),
            Self::Asset(value) => Some((*value & 0x00ff_ffff) as i32),
            _ => None,
        }
    }

    #[inline]
    pub fn truth(&self) -> bool {
        match self {
            Self::Bool(v) => *v,
            Self::Int(v) => *v > 0,
            Self::Long(v) => *v > 0,
            Self::Real(v) => *v > 0.5,
            Self::Array(_)
            | Self::Struct(_)
            | Self::Method(_)
            | Self::Function(_)
            | Self::Builtin(_) => true,
            Self::Text(value) => !value.is_empty(),
            Self::Asset(value) => (value & 0x00ff_ffff) > 0,
            Self::Undefined => false,
        }
    }

    #[inline]
    pub fn array(items: Vec<Self>) -> Self {
        Self::Array(Rc::new(RefCell::new(items)))
    }

    #[inline]
    pub fn object(fields: Variables) -> Self {
        Self::Struct(Rc::new(RefCell::new(StructData::with_fields(fields))))
    }

    #[inline]
    pub(crate) fn is_number(&self) -> bool {
        matches!(
            self,
            Self::Bool(_) | Self::Int(_) | Self::Long(_) | Self::Real(_)
        )
    }

    pub(crate) fn equal(&self, rhs: &Self, epsilon: f64) -> bool {
        match (self, rhs) {
            (Self::Undefined, Self::Undefined) => true,
            (Self::Int(a), Self::Int(b)) => a == b,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Real(a), Self::Real(b)) => a == b || (a - b).abs() <= epsilon,
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => Rc::ptr_eq(a, b),
            (Self::Struct(a), Self::Struct(b)) => Rc::ptr_eq(a, b),
            (Self::Function(a), Self::Function(b)) => a == b,
            (Self::Builtin(a), Self::Builtin(b)) => a == b,
            (Self::Method(a), Self::Method(b)) => {
                a.target == b.target && a.receiver.equal(&b.receiver, epsilon)
            }
            (Self::Asset(a), Self::Asset(b)) => a == b,
            (Self::Asset(a), b) | (b, Self::Asset(a)) if b.is_number() => {
                i64::from(a & 0x00ff_ffff) == b.integer()
            }
            (a, b) if a.is_number() && b.is_number() => {
                if matches!(a, Self::Real(_)) || matches!(b, Self::Real(_)) {
                    let (a, b) = (a.real(), b.real());
                    a == b || (a - b).abs() <= epsilon
                } else {
                    a.integer() == b.integer()
                }
            }
            (Self::Text(text), num) | (num, Self::Text(text)) if num.is_number() => {
                text.trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|parsed| parsed.is_finite())
                    .is_some_and(|parsed| {
                        let b = num.real();
                        parsed == b || (parsed - b).abs() <= epsilon
                    })
            }
            _ => false,
        }
    }

    pub(crate) fn gml_cmp(&self, rhs: &Self) -> std::cmp::Ordering {
        use std::cmp::Ordering;
        match (self, rhs) {
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Text(_), _) => Ordering::Greater,
            (_, Self::Text(_)) => Ordering::Less,
            (Self::Int(a), Self::Int(b)) => a.cmp(b),
            (Self::Long(a), Self::Long(b)) => a.cmp(b),
            _ => self.real().total_cmp(&rhs.real()),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undefined => f.write_str("undefined"),
            Self::Bool(value) => write!(f, "{}", u8::from(*value)),
            Self::Int(value) => write!(f, "{value}"),
            Self::Long(value) => write!(f, "{value}"),
            Self::Real(value) => {
                if !value.is_finite() {
                    return write!(f, "{value}");
                }
                let rounded = (*value * 100.0).round() / 100.0;
                let normalized = if rounded == 0.0 { 0.0 } else { rounded };
                if normalized.fract() == 0.0 {
                    write!(f, "{normalized:.0}")
                } else {
                    let s = format!("{normalized:.2}");
                    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
                    f.write_str(trimmed)
                }
            }
            Self::Text(value) => f.write_str(value),
            Self::Array(value) => write!(f, "<array {}>", value.borrow().len()),
            Self::Struct(_) => f.write_str("<struct>"),
            Self::Function(id) => write!(f, "<function {id}>"),
            Self::Builtin(name) => write!(f, "<builtin {name}>"),
            Self::Method(value) => match &value.target {
                Callable::Code(id) => write!(f, "<method {id}>"),
                Callable::Builtin(name) => write!(f, "<method {name}>"),
            },
            Self::Asset(value) => write!(f, "<asset {:08x}>", value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_string_equality_matches_gml() {
        let eps = 1e-5;
        assert!(Value::Bool(true).equal(&Value::Text(Arc::from("1")), eps));
        assert!(Value::Text(Arc::from("1")).equal(&Value::Bool(true), eps));
        assert!(Value::Bool(false).equal(&Value::Text(Arc::from("0")), eps));
        assert!(Value::Int(1).equal(&Value::Text(Arc::from("1")), eps));
        assert!(Value::Real(2.5).equal(&Value::Text(Arc::from(" 2.5 ")), eps));
        assert!(!Value::Int(0).equal(&Value::Text(Arc::from("")), eps));
        assert!(!Value::Int(0).equal(&Value::Text(Arc::from("abc")), eps));
        assert!(!Value::Bool(true).equal(&Value::Text(Arc::from("0")), eps));
    }

    #[test]
    fn selector_id_rejects_undefined_and_non_numeric_sentinels() {
        assert_eq!(Value::Int(0).selector_id(), Some(0));
        assert_eq!(Value::Int(100_005).selector_id(), Some(100_005));
        assert_eq!(Value::Real(0.0).selector_id(), Some(0));
        assert_eq!(Value::Long(42).selector_id(), Some(42));
        assert_eq!(Value::Asset(0x0100_0007).selector_id(), Some(7));
        assert_eq!(Value::Undefined.selector_id(), None);
        assert_eq!(Value::Bool(false).selector_id(), None);
        assert_eq!(Value::Bool(true).selector_id(), None);
        assert_eq!(Value::Text(Arc::from("0")).selector_id(), None);
    }
}
