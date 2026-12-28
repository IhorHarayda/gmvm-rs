use crate::decompiler::assets::AssetKind;

/// Instance/variable scope qualifier in GML.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Implicit,
    SelfScope,
    Other,
    All,
    Noone,
    Global,
    Local,
    Static,
    Arg,
    Builtin,
    Object(usize, String),
    Instance(u32, String),
}

/// Accessor syntax for indexed expressions in GML.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessorKind {
    /// `arr[i]` or `arr[i, j]`
    Array,
    /// `list[| i]`
    List,
    /// `map[? k]`
    Map,
    /// `grid[# x, y]`
    Grid,
    /// `arr[@ i]`
    ArrayRef,
    /// `struct[$ key]`
    Struct,
}

/// A GML l-value / variable reference.
#[derive(Clone, Debug, PartialEq)]
pub enum VarRef {
    Simple {
        scope: Scope,
        name: String,
    },
    Field {
        target: Box<Expr>,
        name: String,
    },
    Index {
        target: Box<Expr>,
        indices: Vec<Expr>,
        accessor: AccessorKind,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    IntDiv,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    And,
    Or,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    Nullish,
}

impl BinOp {
    /// Precedence matching GML operator precedence (higher binds tighter).
    pub fn precedence(self) -> u8 {
        match self {
            Self::Nullish => 1,
            Self::Or => 2,
            Self::And => 3,
            Self::Eq | Self::Neq | Self::Lt | Self::Lte | Self::Gt | Self::Gte => 4,
            Self::BitOr => 5,
            Self::BitXor => 6,
            Self::BitAnd => 7,
            Self::Shl | Self::Shr => 8,
            Self::Add | Self::Sub => 9,
            Self::Mul | Self::Div | Self::IntDiv | Self::Mod => 10,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::IntDiv => "div",
            Self::Mod => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::And => "&&",
            Self::Or => "||",
            Self::Eq => "==",
            Self::Neq => "!=",
            Self::Lt => "<",
            Self::Lte => "<=",
            Self::Gt => ">",
            Self::Gte => ">=",
            Self::Nullish => "??",
        }
    }

    pub fn to_assign_op(self) -> Option<AssignOp> {
        match self {
            Self::Add => Some(AssignOp::Add),
            Self::Sub => Some(AssignOp::Sub),
            Self::Mul => Some(AssignOp::Mul),
            Self::Div => Some(AssignOp::Div),
            Self::Mod => Some(AssignOp::Mod),
            Self::BitAnd => Some(AssignOp::BitAnd),
            Self::BitOr => Some(AssignOp::BitOr),
            Self::BitXor => Some(AssignOp::BitXor),
            Self::Nullish => Some(AssignOp::Nullish),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignOp {
    Assign,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Nullish,
}

impl AssignOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assign => "=",
            Self::Add => "+=",
            Self::Sub => "-=",
            Self::Mul => "*=",
            Self::Div => "/=",
            Self::Mod => "%=",
            Self::BitAnd => "&=",
            Self::BitOr => "|=",
            Self::BitXor => "^=",
            Self::Nullish => "??=",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Int(i64),
    Float(f64),
    Bool(bool),
    String(String),
    Undefined,
    AssetRef {
        kind: AssetKind,
        id: usize,
        name: String,
    },
    InstRef {
        id: u32,
        name: String,
    },
    Var(VarRef),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Ternary {
        cond: Box<Expr>,
        then_expr: Box<Expr>,
        else_expr: Box<Expr>,
    },
    Call {
        name: String,
        args: Vec<Expr>,
    },
    CallExpr {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    NewObject {
        ctor: Box<Expr>,
        args: Vec<Expr>,
    },
    ArrayLiteral(Vec<Expr>),
    StructLiteral {
        fields: Vec<(String, Expr)>,
    },
    FunctionExpr {
        name: Option<String>,
        params: Vec<String>,
        is_constructor: bool,
        parent_call: Option<(String, Vec<Expr>)>,
        body: Vec<Stmt>,
    },
    PreInc(Box<VarRef>),
    PreDec(Box<VarRef>),
    PostInc(Box<VarRef>),
    PostDec(Box<VarRef>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SwitchCase {
    /// `None` means `default:`.
    pub labels: Vec<Option<Expr>>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    Assign {
        target: VarRef,
        op: AssignOp,
        value: Expr,
    },
    VarDecl {
        name: String,
        init: Option<Expr>,
    },
    StaticDecl {
        name: String,
        init: Expr,
    },
    Expr(Expr),
    If {
        cond: Expr,
        then_body: Vec<Stmt>,
        else_body: Vec<Stmt>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    DoUntil {
        body: Vec<Stmt>,
        cond: Expr,
    },
    Repeat {
        count: Expr,
        body: Vec<Stmt>,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Box<Stmt>>,
        body: Vec<Stmt>,
    },
    Switch {
        expr: Expr,
        cases: Vec<SwitchCase>,
    },
    With {
        target: Expr,
        body: Vec<Stmt>,
    },
    TryCatch {
        try_body: Vec<Stmt>,
        catch_var: Option<String>,
        catch_body: Vec<Stmt>,
        finally_body: Vec<Stmt>,
    },
    Return(Option<Expr>),
    Exit,
    Break,
    Continue,
    Throw(Expr),
    Delete(Expr),
    FunctionDecl {
        name: String,
        params: Vec<String>,
        is_constructor: bool,
        parent_call: Option<(String, Vec<Expr>)>,
        body: Vec<Stmt>,
    },
    Comment(String),
}
