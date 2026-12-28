use crate::decompiler::ast::{
    AccessorKind, BinOp, Expr, Scope, Stmt, SwitchCase, UnaryOp, VarRef,
};
use std::fmt::Write;

/// Render a list of GML AST statements into clean, formatted GameMaker LTS 2026 source code.
pub fn print_gml(stmts: &[Stmt]) -> String {
    let mut out = String::with_capacity(1024);
    let mut printer = Printer {
        out: &mut out,
        indent: 0,
    };
    printer.print_stmts(stmts);
    out
}

struct Printer<'a> {
    out: &'a mut String,
    indent: usize,
}

impl<'a> Printer<'a> {
    fn write_indent(&mut self) {
        for _ in 0..self.indent {
            self.out.push_str("    ");
        }
    }

    fn print_stmts(&mut self, stmts: &[Stmt]) {
        for stmt in stmts {
            self.print_stmt(stmt);
        }
    }

    fn print_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Assign { target, op, value } => {
                self.write_indent();
                self.print_varref(target);
                let _ = write!(self.out, " {} ", op.as_str());
                self.print_expr(value, 0);
                self.out.push_str(";\n");
            }
            Stmt::VarDecl { name, init } => {
                self.write_indent();
                let _ = write!(self.out, "var {name}");
                if let Some(expr) = init {
                    self.out.push_str(" = ");
                    self.print_expr(expr, 0);
                }
                self.out.push_str(";\n");
            }
            Stmt::StaticDecl { name, init } => {
                self.write_indent();
                let _ = write!(self.out, "static {name} = ");
                self.print_expr(init, 0);
                self.out.push_str(";\n");
            }
            Stmt::Expr(expr) => {
                self.write_indent();
                self.print_expr(expr, 0);
                self.out.push_str(";\n");
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.write_indent();
                self.print_if_chain(cond, then_body, else_body);
            }
            Stmt::While { cond, body } => {
                self.write_indent();
                self.out.push_str("while (");
                self.print_expr(cond, 0);
                self.out.push_str(")\n");
                self.print_block(body);
            }
            Stmt::DoUntil { body, cond } => {
                self.write_indent();
                self.out.push_str("do\n");
                self.print_block(body);
                self.write_indent();
                self.out.push_str("until (");
                self.print_expr(cond, 0);
                self.out.push_str(");\n");
            }
            Stmt::Repeat { count, body } => {
                self.write_indent();
                self.out.push_str("repeat (");
                self.print_expr(count, 0);
                self.out.push_str(")\n");
                self.print_block(body);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                self.write_indent();
                self.out.push_str("for (");
                if let Some(init_s) = init {
                    self.print_inline_stmt(init_s);
                }
                self.out.push_str("; ");
                if let Some(c) = cond {
                    self.print_expr(c, 0);
                }
                self.out.push_str("; ");
                if let Some(step_s) = step {
                    self.print_inline_stmt(step_s);
                }
                self.out.push_str(")\n");
                self.print_block(body);
            }
            Stmt::Switch { expr, cases } => {
                self.write_indent();
                self.out.push_str("switch (");
                self.print_expr(expr, 0);
                self.out.push_str(")\n");
                self.write_indent();
                self.out.push_str("{\n");
                self.indent += 1;
                for case in cases {
                    self.print_switch_case(case);
                }
                self.indent -= 1;
                self.write_indent();
                self.out.push_str("}\n");
            }
            Stmt::With { target, body } => {
                self.write_indent();
                self.out.push_str("with (");
                self.print_expr(target, 0);
                self.out.push_str(")\n");
                self.print_block(body);
            }
            Stmt::TryCatch {
                try_body,
                catch_var,
                catch_body,
                finally_body,
            } => {
                self.write_indent();
                self.out.push_str("try\n");
                self.print_block(try_body);
                if !catch_body.is_empty() || catch_var.is_some() {
                    self.write_indent();
                    let _ = write!(
                        self.out,
                        "catch ({})\n",
                        catch_var.as_deref().unwrap_or("_ex")
                    );
                    self.print_block(catch_body);
                }
                if !finally_body.is_empty() {
                    self.write_indent();
                    self.out.push_str("finally\n");
                    self.print_block(finally_body);
                }
            }
            Stmt::Return(expr) => {
                self.write_indent();
                if let Some(e) = expr {
                    self.out.push_str("return ");
                    self.print_expr(e, 0);
                    self.out.push_str(";\n");
                } else {
                    self.out.push_str("return;\n");
                }
            }
            Stmt::Exit => {
                self.write_indent();
                self.out.push_str("exit;\n");
            }
            Stmt::Break => {
                self.write_indent();
                self.out.push_str("break;\n");
            }
            Stmt::Continue => {
                self.write_indent();
                self.out.push_str("continue;\n");
            }
            Stmt::Throw(expr) => {
                self.write_indent();
                self.out.push_str("throw ");
                self.print_expr(expr, 0);
                self.out.push_str(";\n");
            }
            Stmt::Delete(expr) => {
                self.write_indent();
                self.out.push_str("delete ");
                self.print_expr(expr, 0);
                self.out.push_str(";\n");
            }
            Stmt::FunctionDecl {
                name,
                params,
                is_constructor,
                parent_call,
                body,
            } => {
                self.write_indent();
                let _ = write!(self.out, "function {name}({})", params.join(", "));
                if let Some((parent, args)) = parent_call {
                    let _ = write!(self.out, " : {parent}(");
                    for (i, a) in args.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        self.print_expr(a, 0);
                    }
                    self.out.push(')');
                }
                if *is_constructor {
                    self.out.push_str(" constructor");
                }
                self.out.push('\n');
                self.print_block(body);
            }
            Stmt::Comment(text) => {
                self.write_indent();
                let _ = writeln!(self.out, "// {text}");
            }
        }
    }

    fn print_if_chain(&mut self, cond: &Expr, then_body: &[Stmt], else_body: &[Stmt]) {
        self.out.push_str("if (");
        self.print_expr(cond, 0);
        self.out.push_str(")\n");
        self.print_block(then_body);
        if !else_body.is_empty() {
            if else_body.len() == 1 {
                if let Stmt::If {
                    cond: c2,
                    then_body: t2,
                    else_body: e2,
                } = &else_body[0]
                {
                    self.write_indent();
                    self.out.push_str("else ");
                    self.print_if_chain(c2, t2, e2);
                    return;
                }
            }
            self.write_indent();
            self.out.push_str("else\n");
            self.print_block(else_body);
        }
    }

    fn print_block(&mut self, stmts: &[Stmt]) {
        self.write_indent();
        self.out.push_str("{\n");
        self.indent += 1;
        self.print_stmts(stmts);
        self.indent -= 1;
        self.write_indent();
        self.out.push_str("}\n");
    }

    fn print_switch_case(&mut self, case: &SwitchCase) {
        for label in &case.labels {
            self.write_indent();
            match label {
                Some(expr) => {
                    self.out.push_str("case ");
                    self.print_expr(expr, 0);
                    self.out.push_str(":\n");
                }
                None => self.out.push_str("default:\n"),
            }
        }
        self.indent += 1;
        self.print_stmts(&case.body);
        self.indent -= 1;
    }

    fn print_inline_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Assign { target, op, value } => {
                self.print_varref(target);
                let _ = write!(self.out, " {} ", op.as_str());
                self.print_expr(value, 0);
            }
            Stmt::VarDecl { name, init } => {
                let _ = write!(self.out, "var {name}");
                if let Some(expr) = init {
                    self.out.push_str(" = ");
                    self.print_expr(expr, 0);
                }
            }
            Stmt::Expr(expr) => self.print_expr(expr, 0),
            _ => {}
        }
    }

    fn print_varref(&mut self, v: &VarRef) {
        match v {
            VarRef::Simple { scope, name } => match scope {
                Scope::Implicit | Scope::Local | Scope::Static | Scope::Arg | Scope::Builtin => {
                    self.out.push_str(name.strip_prefix("gml_Script_").unwrap_or(name));
                }
                Scope::SelfScope => {
                    let _ = write!(self.out, "self.{name}");
                }
                Scope::Other => {
                    let _ = write!(self.out, "other.{name}");
                }
                Scope::All => {
                    let _ = write!(self.out, "all.{name}");
                }
                Scope::Noone => {
                    let _ = write!(self.out, "noone.{name}");
                }
                Scope::Global => {
                    let _ = write!(self.out, "global.{name}");
                }
                Scope::Object(_, obj_name) => {
                    let _ = write!(self.out, "{obj_name}.{name}");
                }
                Scope::Instance(_, inst_name) => {
                    let _ = write!(self.out, "{inst_name}.{name}");
                }
            },
            VarRef::Field { target, name } => {
                let needs_parens = matches!(
                    target.as_ref(),
                    Expr::Binary { .. } | Expr::Ternary { .. } | Expr::Unary { .. }
                );
                if needs_parens {
                    self.out.push('(');
                    self.print_expr(target, 0);
                    self.out.push(')');
                } else {
                    self.print_expr(target, 12);
                }
                let _ = write!(self.out, ".{name}");
            }
            VarRef::Index {
                target,
                indices,
                accessor,
            } => {
                self.print_expr(target, 12);
                self.out.push('[');
                match accessor {
                    AccessorKind::Array => {}
                    AccessorKind::List => self.out.push_str("| "),
                    AccessorKind::Map => self.out.push_str("? "),
                    AccessorKind::Grid => self.out.push_str("# "),
                    AccessorKind::ArrayRef => self.out.push_str("@ "),
                    AccessorKind::Struct => self.out.push_str("$ "),
                }
                for (i, idx) in indices.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.print_expr(idx, 0);
                }
                self.out.push(']');
            }
        }
    }

    fn print_expr(&mut self, expr: &Expr, parent_prec: u8) {
        match expr {
            Expr::Int(v) => {
                let _ = write!(self.out, "{v}");
            }
            Expr::Float(v) => {
                if v.is_nan() {
                    self.out.push_str("NaN");
                } else if v.is_infinite() {
                    if v.is_sign_negative() {
                        self.out.push_str("-infinity");
                    } else {
                        self.out.push_str("infinity");
                    }
                } else if v.fract() == 0.0 && v.abs() < 1e15 {
                    let _ = write!(self.out, "{}", *v as i64);
                } else {
                    let _ = write!(self.out, "{v}");
                }
            }
            Expr::Bool(b) => {
                self.out.push_str(if *b { "true" } else { "false" });
            }
            Expr::String(s) => {
                self.out.push('"');
                for ch in s.chars() {
                    match ch {
                        '"' => self.out.push_str("\\\""),
                        '\\' => self.out.push_str("\\\\"),
                        '\n' => self.out.push_str("\\n"),
                        '\r' => self.out.push_str("\\r"),
                        '\t' => self.out.push_str("\\t"),
                        c => self.out.push(c),
                    }
                }
                self.out.push('"');
            }
            Expr::Undefined => self.out.push_str("undefined"),
            Expr::AssetRef { name, .. } | Expr::InstRef { name, .. } => {
                self.out.push_str(name);
            }
            Expr::Var(v) => self.print_varref(v),
            Expr::Unary { op, expr } => {
                let sym = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                    UnaryOp::BitNot => "~",
                };
                self.out.push_str(sym);
                let wrap = matches!(
                    expr.as_ref(),
                    Expr::Binary { .. } | Expr::Ternary { .. }
                );
                if wrap {
                    self.out.push('(');
                    self.print_expr(expr, 0);
                    self.out.push(')');
                } else {
                    self.print_expr(expr, 11);
                }
            }
            Expr::Binary { op, left, right } => {
                let prec = op.precedence();
                let need_parens = prec < parent_prec;
                if need_parens {
                    self.out.push('(');
                }
                self.print_expr(left, prec);
                let _ = write!(self.out, " {} ", op.as_str());
                // Right operand needs higher prec for non-associative / subtraction / division
                let right_prec = match op {
                    BinOp::Sub | BinOp::Div | BinOp::IntDiv | BinOp::Mod => prec + 1,
                    _ => prec,
                };
                self.print_expr(right, right_prec);
                if need_parens {
                    self.out.push(')');
                }
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                if parent_prec > 0 {
                    self.out.push('(');
                }
                self.print_expr(cond, 1);
                self.out.push_str(" ? ");
                self.print_expr(then_expr, 0);
                self.out.push_str(" : ");
                self.print_expr(else_expr, 0);
                if parent_prec > 0 {
                    self.out.push(')');
                }
            }
            Expr::Call { name, args } => {
                let _ = write!(self.out, "{name}(");
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.print_expr(arg, 0);
                }
                self.out.push(')');
            }
            Expr::CallExpr { callee, args } => {
                self.print_expr(callee, 12);
                self.out.push('(');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.print_expr(arg, 0);
                }
                self.out.push(')');
            }
            Expr::NewObject { ctor, args } => {
                self.out.push_str("new ");
                self.print_expr(ctor, 12);
                self.out.push('(');
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.print_expr(arg, 0);
                }
                self.out.push(')');
            }
            Expr::ArrayLiteral(items) => {
                self.out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    self.print_expr(item, 0);
                }
                self.out.push(']');
            }
            Expr::StructLiteral { fields } => {
                if fields.is_empty() {
                    self.out.push_str("{}");
                } else {
                    self.out.push_str("{ ");
                    for (i, (k, v)) in fields.iter().enumerate() {
                        if i > 0 {
                            self.out.push_str(", ");
                        }
                        let _ = write!(self.out, "{k}: ");
                        self.print_expr(v, 0);
                    }
                    self.out.push_str(" }");
                }
            }
            Expr::FunctionExpr {
                name,
                params,
                is_constructor,
                body,
                ..
            } => {
                self.out.push_str("function");
                if let Some(n) = name {
                    let _ = write!(self.out, " {n}");
                }
                let _ = write!(self.out, "({})", params.join(", "));
                if *is_constructor {
                    self.out.push_str(" constructor");
                }
                self.out.push_str(" {\n");
                self.indent += 1;
                self.print_stmts(body);
                self.indent -= 1;
                self.write_indent();
                self.out.push('}');
            }
            Expr::PreInc(v) => {
                self.out.push_str("++");
                self.print_varref(v);
            }
            Expr::PreDec(v) => {
                self.out.push_str("--");
                self.print_varref(v);
            }
            Expr::PostInc(v) => {
                self.print_varref(v);
                self.out.push_str("++");
            }
            Expr::PostDec(v) => {
                self.print_varref(v);
                self.out.push_str("--");
            }
        }
    }
}
