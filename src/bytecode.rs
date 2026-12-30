#[cfg(target_os = "none")]
#[allow(unused_imports)]
use crate::{float_ext::FloatMath as _, std};
#[cfg(target_os = "none")]
#[allow(unused_imports)]
use alloc::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
use crate::archive::Cursor;
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    Real,
    Float,
    Int,
    Long,
    Bool,
    Variable,
    String,
    Instance,
    Unsigned,
    Short,
    Unknown(u8),
}

impl Type {
    #[inline]
    pub(crate) fn from_byte(kind: u8) -> Self {
        match kind {
            0 => Self::Real,
            1 => Self::Float,
            2 => Self::Int,
            3 => Self::Long,
            4 => Self::Bool,
            5 => Self::Variable,
            6 => Self::String,
            7 => Self::Instance,
            10 => Self::Unsigned,
            15 => Self::Short,
            value => Self::Unknown(value),
        }
    }

    #[inline(always)]
    pub fn width(self) -> usize {
        match self {
            Self::Real | Self::Long => 8,
            Self::Variable => 16,
            _ => 4,
        }
    }

    #[inline(always)]
    pub(crate) fn is_integral(self) -> bool {
        matches!(
            self,
            Self::Short | Self::Int | Self::Long | Self::Unsigned | Self::Instance
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opcode {
    Conv,
    Mul,
    Div,
    Quotient,
    Mod,
    Add,
    Sub,
    And,
    Or,
    Xor,
    Neg,
    Not,
    Shl,
    Shr,
    Compare,
    Store,
    Dup,
    Return,
    Exit,
    Discard,
    Branch,
    BranchTrue,
    BranchFalse,
    WithEnter,
    WithNext,
    Push,
    PushLocal,
    PushGlobal,
    PushBuiltin,
    PushShort,
    Call,
    CallValue,
    Extended,
}

impl Opcode {
    #[inline(always)]
    pub(crate) fn is_push(self) -> bool {
        matches!(
            self,
            Self::Push | Self::PushShort | Self::PushLocal | Self::PushGlobal | Self::PushBuiltin
        )
    }

    #[inline(always)]
    pub(crate) fn is_branch(self) -> bool {
        matches!(
            self,
            Self::Branch | Self::BranchTrue | Self::BranchFalse | Self::WithEnter | Self::WithNext
        )
    }

    fn from_byte(byte: u8, legacy: bool) -> Option<Self> {
        use Opcode::*;
        let op = if legacy {
            match byte {
                0x03..=0x10 => byte + 4,
                0x11..=0x16 => 0x15,
                0x41 => 0x45,
                0x82 => 0x86,
                0x9d..=0x9f | 0xb7..=0xb9 | 0xbb..=0xbc | 0xda => byte - 1,
                _ => byte,
            }
        } else {
            byte
        };
        Some(match op {
            0x07 => Conv,
            0x08 => Mul,
            0x09 => Div,
            0x0a => Quotient,
            0x0b => Mod,
            0x0c => Add,
            0x0d => Sub,
            0x0e => And,
            0x0f => Or,
            0x10 => Xor,
            0x11 => Neg,
            0x12 => Not,
            0x13 => Shl,
            0x14 => Shr,
            0x15 => Compare,
            0x45 => Store,
            0x86 => Dup,
            0x9c => Return,
            0x9d => Exit,
            0x9e => Discard,
            0xb6 => Branch,
            0xb7 => BranchTrue,
            0xb8 => BranchFalse,
            0xba => WithEnter,
            0xbb => WithNext,
            0xc0 => Push,
            0xc1 => PushLocal,
            0xc2 => PushGlobal,
            0xc3 => PushBuiltin,
            0x84 => PushShort,
            0xd9 => Call,
            0x99 => CallValue,
            0xff => Extended,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Instruction {
    pub address: usize,
    pub opcode: Opcode,
    pub first: Type,
    pub second: Type,
    pub immediate: i16,
    pub extra: u8,
    pub comparison: u8,
    pub operand: u64,
    pub(crate) target: Option<usize>,
    pub(crate) symbol: Option<usize>,
    pub(crate) local_slot: u16,
}

impl Instruction {
    pub(crate) fn read(reader: &mut Cursor<'_>, legacy: bool) -> Result<Self> {
        let address = reader.position();
        let word = reader.uint()?;
        let raw_op = (word >> 24) as u8;
        let opcode = Opcode::from_byte(raw_op, legacy)
            .ok_or_else(|| Error::new(format!("unknown opcode {raw_op:#04x} at {address:#x}")))?;
        let first = if opcode == Opcode::PushShort {
            Type::Short
        } else {
            Type::from_byte(((word >> 16) & 15) as u8)
        };
        let second = Type::from_byte(((word >> 20) & 15) as u8);
        let immediate = word as i16;
        let operand = match opcode {
            op if op.is_push() => match first {
                Type::Real | Type::Long => reader.long()? as u64,
                Type::Int | Type::Variable | Type::String | Type::Float | Type::Unsigned => {
                    u64::from(reader.uint()?)
                }
                Type::Short | Type::Bool => 0,
                _ => {
                    return Err(Error::new(format!(
                        "unknown push type {first:?} at {address:#x}"
                    )));
                }
            },
            Opcode::Store if first != Type::Short => u64::from(reader.uint()?),
            Opcode::Call => u64::from(reader.uint()?),
            Opcode::Extended if first == Type::Int => u64::from(reader.uint()?),
            _ => 0,
        };
        let comparison = if legacy && opcode == Opcode::Compare {
            raw_op - 0x10
        } else {
            (word >> 8) as u8
        };
        let displacement = word & 0x00ff_ffff;
        let target = if opcode.is_branch() && displacement != 0x00f0_0000 {
            let shift = if legacy { 8 } else { 9 };
            let words = ((displacement << shift) as i32) >> shift;
            Some(
                address
                    .checked_add_signed(words as isize * 4)
                    .ok_or_else(|| Error::new(format!("invalid branch at {address:#x}")))?,
            )
        } else {
            None
        };
        Ok(Self {
            address,
            opcode,
            first,
            second,
            immediate,
            extra: word as u8,
            comparison,
            operand,
            target,
            symbol: None,
            local_slot: u16::MAX,
        })
    }

    #[inline(always)]
    pub(crate) fn variable(self) -> bool {
        (self.opcode.is_push() && self.first == Type::Variable)
            || (self.opcode == Opcode::Store && self.first != Type::Short)
    }

    #[inline(always)]
    pub(crate) fn takes_symbol(self, function: bool) -> bool {
        let optional = (self.opcode.is_push() && self.first == Type::Int)
            || (self.opcode == Opcode::Extended && self.immediate == -11);
        if function {
            self.opcode == Opcode::Call || optional
        } else {
            self.variable() || optional
        }
    }

    #[inline(always)]
    pub(crate) fn variable_access(self) -> u8 {
        ((self.operand >> 24) & 0xf8) as u8
    }
}
