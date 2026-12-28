use crate::decompiler::assets::{AssetIndex, AssetKind};
use crate::decompiler::ast::{AssignOp, BinOp, Expr, Scope, Stmt, SwitchCase, VarRef};
use crate::decompiler::decompile::decompile_code;
use crate::decompiler::TargetPlatform;
use crate::program::Program;
use crate::value::FxHashMap;

/// Inter-procedurally inferred `(param_index -> AssetKind)` map for user-defined scripts.
///
/// Built by scanning script ASTs in 2 fixed-point passes: whenever a script passes
/// `argumentN` (or named parameter `params[N]`) directly into a known asset-typed builtin,
/// field, or already-inferred helper script without arithmetic or conflicting asset kinds,
/// callers can safely resolve numeric asset IDs at that parameter position.
#[derive(Clone, Debug, Default)]
pub struct ScriptParamHints {
    /// Maps script/function name -> `(param_index -> AssetKind)`.
    params: FxHashMap<String, FxHashMap<usize, AssetKind>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParamState {
    Kind(AssetKind),
    Conflict,
}

impl ScriptParamHints {
    /// Returns the inferred `AssetKind` for `(func, param_idx)`, if unambiguous.
    pub fn get(&self, func: &str, idx: usize) -> Option<AssetKind> {
        self.params.get(func).and_then(|m| m.get(&idx).copied())
    }

    /// Total number of `(script, param_index)` hints inferred.
    pub fn len(&self) -> usize {
        self.params.values().map(|m| m.len()).sum()
    }

    /// Returns true if no hints were inferred.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Infers script parameter asset kinds across all script/global-script `CODE` entries.
    pub fn infer_from_program(program: &Program, assets: &AssetIndex) -> Self {
        let mut units: Vec<(String, Vec<String>, Vec<Stmt>)> = Vec::new();
        for (cid, code) in program.codes.iter().enumerate() {
            if assets.code_parents.get(cid).copied().flatten().is_some() {
                continue;
            }
            let name = code.name.as_ref();
            let is_script = name.starts_with("gml_Script_") || name.starts_with("gml_GlobalScript_");
            if !is_script {
                continue;
            }
            let Ok(stmts) = decompile_code(program, assets, cid) else {
                continue;
            };
            collect_script_units(name, &stmts, &mut units);
        }
        Self::infer_from_units(&units)
    }

    /// Infers hints from a list of `(func_name, named_params, body)` units using 2 fixed-point passes.
    pub fn infer_from_units(units: &[(String, Vec<String>, Vec<Stmt>)]) -> Self {
        let mut hints = Self::default();
        for _pass in 0..2 {
            let mut next_params: FxHashMap<String, FxHashMap<usize, AssetKind>> =
                FxHashMap::default();
            for (func_name, param_names, body) in units {
                let mut states: FxHashMap<usize, ParamState> = FxHashMap::default();
                let mut ctx = InferCtx {
                    param_names,
                    existing: &hints,
                    states: &mut states,
                };
                ctx.scan_stmts(body);
                let mut resolved: FxHashMap<usize, AssetKind> = FxHashMap::default();
                for (idx, st) in states {
                    if let ParamState::Kind(k) = st {
                        resolved.insert(idx, k);
                    }
                }
                if !resolved.is_empty() {
                    next_params.insert(func_name.clone(), resolved);
                }
            }
            if next_params == hints.params {
                break;
            }
            hints.params = next_params;
        }
        hints
    }
}

fn collect_script_units(
    code_name: &str,
    stmts: &[Stmt],
    out: &mut Vec<(String, Vec<String>, Vec<Stmt>)>,
) {
    let mut found_fn = false;
    for s in stmts {
        if let Stmt::FunctionDecl {
            name, params, body, ..
        } = s
        {
            found_fn = true;
            out.push((name.clone(), params.clone(), body.clone()));
            collect_nested_functions(body, out);
        }
    }
    if !found_fn {
        if let Some(stripped) = code_name
            .strip_prefix("gml_Script_")
            .or_else(|| code_name.strip_prefix("gml_GlobalScript_"))
        {
            out.push((stripped.to_string(), Vec::new(), stmts.to_vec()));
        }
    }
}

fn collect_nested_functions(stmts: &[Stmt], out: &mut Vec<(String, Vec<String>, Vec<Stmt>)>) {
    for s in stmts {
        match s {
            Stmt::FunctionDecl {
                name, params, body, ..
            } => {
                out.push((name.clone(), params.clone(), body.clone()));
                collect_nested_functions(body, out);
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                collect_nested_functions(then_body, out);
                collect_nested_functions(else_body, out);
            }
            Stmt::While { body, .. }
            | Stmt::DoUntil { body, .. }
            | Stmt::Repeat { body, .. }
            | Stmt::For { body, .. }
            | Stmt::With { body, .. } => collect_nested_functions(body, out),
            Stmt::Switch { cases, .. } => {
                for c in cases {
                    collect_nested_functions(&c.body, out);
                }
            }
            Stmt::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } => {
                collect_nested_functions(try_body, out);
                collect_nested_functions(catch_body, out);
                collect_nested_functions(finally_body, out);
            }
            _ => {}
        }
    }
}

struct InferCtx<'a> {
    param_names: &'a [String],
    existing: &'a ScriptParamHints,
    states: &'a mut FxHashMap<usize, ParamState>,
}

impl<'a> InferCtx<'a> {
    fn param_index(&self, expr: &Expr) -> Option<usize> {
        match expr {
            Expr::Var(VarRef::Simple { name, .. }) => {
                if let Some(pos) = self.param_names.iter().position(|p| p == name) {
                    return Some(pos);
                }
                if let Some(rest) = name.strip_prefix("argument") {
                    if let Ok(idx) = rest.parse::<usize>() {
                        if idx < 16 {
                            return Some(idx);
                        }
                    }
                }
                None
            }
            Expr::Var(VarRef::Index {
                target, indices, ..
            }) if indices.len() == 1 => {
                if matches!(
                    target.as_ref(),
                    Expr::Var(VarRef::Simple { name, .. }) if name == "argument"
                ) {
                    if let Expr::Int(idx) = indices[0] {
                        if (0..16).contains(&idx) {
                            return Some(idx as usize);
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn record_kind(&mut self, idx: usize, kind: AssetKind) {
        match self.states.get(&idx).copied() {
            None => {
                self.states.insert(idx, ParamState::Kind(kind));
            }
            Some(ParamState::Kind(prev)) if prev == kind => {}
            Some(_) => {
                self.states.insert(idx, ParamState::Conflict);
            }
        }
    }

    fn poison(&mut self, idx: usize) {
        self.states.insert(idx, ParamState::Conflict);
    }

    fn scan_stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            self.scan_stmt(s);
        }
    }

    fn scan_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Assign { target, op, value } => {
                if *op == AssignOp::Assign {
                    if let Some((kind, min_id)) = expected_kind_for_varref_static(target) {
                        if min_id <= 1 {
                            if let Some(idx) = self.param_index(value) {
                                self.record_kind(idx, kind);
                            }
                        }
                    }
                } else if let Some(idx) = self.param_index(value) {
                    // Used in compound arithmetic assignment (+=, -=, etc.)
                    self.poison(idx);
                }
                self.scan_varref(target);
                self.scan_expr(value);
            }
            Stmt::VarDecl { name, init } => {
                if let Some(init) = init {
                    if let Some((kind, min_id)) = expected_kind_for_var_name_static(name) {
                        if min_id <= 1 {
                            if let Some(idx) = self.param_index(init) {
                                self.record_kind(idx, kind);
                            }
                        }
                    }
                    self.scan_expr(init);
                }
            }
            Stmt::StaticDecl { name, init } => {
                if let Some((kind, min_id)) = expected_kind_for_var_name_static(name) {
                    if min_id <= 1 {
                        if let Some(idx) = self.param_index(init) {
                            self.record_kind(idx, kind);
                        }
                    }
                }
                self.scan_expr(init);
            }
            Stmt::Expr(e) => self.scan_expr(e),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => {
                self.scan_expr(cond);
                self.scan_stmts(then_body);
                self.scan_stmts(else_body);
            }
            Stmt::While { cond, body } | Stmt::DoUntil { body, cond } => {
                self.scan_expr(cond);
                self.scan_stmts(body);
            }
            Stmt::Repeat { count, body } => {
                if let Some(idx) = self.param_index(count) {
                    self.poison(idx);
                }
                self.scan_expr(count);
                self.scan_stmts(body);
            }
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(i) = init {
                    self.scan_stmt(i);
                }
                if let Some(c) = cond {
                    self.scan_expr(c);
                }
                if let Some(s) = step {
                    self.scan_stmt(s);
                }
                self.scan_stmts(body);
            }
            Stmt::Switch { expr, cases } => {
                self.scan_expr(expr);
                for c in cases {
                    for l in &c.labels {
                        if let Some(le) = l {
                            self.scan_expr(le);
                        }
                    }
                    self.scan_stmts(&c.body);
                }
            }
            Stmt::With { target, body } => {
                if let Some(idx) = self.param_index(target) {
                    self.record_kind(idx, AssetKind::Object);
                }
                self.scan_expr(target);
                self.scan_stmts(body);
            }
            Stmt::TryCatch {
                try_body,
                catch_body,
                finally_body,
                ..
            } => {
                self.scan_stmts(try_body);
                self.scan_stmts(catch_body);
                self.scan_stmts(finally_body);
            }
            Stmt::Return(Some(e)) | Stmt::Throw(e) | Stmt::Delete(e) => self.scan_expr(e),
            // Don't mix inner function parameters with outer function parameters
            Stmt::FunctionDecl { .. }
            | Stmt::Return(None)
            | Stmt::Exit
            | Stmt::Break
            | Stmt::Continue
            | Stmt::Comment(_) => {}
        }
    }

    fn scan_varref(&mut self, v: &VarRef) {
        match v {
            VarRef::Simple { .. } => {}
            VarRef::Field { target, .. } => {
                if let Some(idx) = self.param_index(target) {
                    self.record_kind(idx, AssetKind::Object);
                }
                self.scan_expr(target);
            }
            VarRef::Index {
                target, indices, ..
            } => {
                self.scan_expr(target);
                for i in indices {
                    if let Some(idx) = self.param_index(i) {
                        self.poison(idx);
                    }
                    self.scan_expr(i);
                }
            }
        }
    }

    fn scan_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Var(v) => self.scan_varref(v),
            Expr::Unary { op, expr } => {
                if matches!(op, crate::decompiler::ast::UnaryOp::Neg | crate::decompiler::ast::UnaryOp::BitNot) {
                    if let Some(idx) = self.param_index(expr) {
                        self.poison(idx);
                    }
                }
                self.scan_expr(expr);
            }
            Expr::Binary { op, left, right } => {
                let is_arith_or_order = matches!(
                    op,
                    BinOp::Add
                        | BinOp::Sub
                        | BinOp::Mul
                        | BinOp::Div
                        | BinOp::IntDiv
                        | BinOp::Mod
                        | BinOp::BitAnd
                        | BinOp::BitOr
                        | BinOp::BitXor
                        | BinOp::Shl
                        | BinOp::Shr
                        | BinOp::Lt
                        | BinOp::Lte
                        | BinOp::Gt
                        | BinOp::Gte
                );
                if is_arith_or_order {
                    if let Some(idx) = self.param_index(left) {
                        self.poison(idx);
                    }
                    if let Some(idx) = self.param_index(right) {
                        self.poison(idx);
                    }
                } else if matches!(op, BinOp::Eq | BinOp::Neq) {
                    if let Some((kind, min_id)) = hint_from_expr_static(left) {
                        if min_id <= 1 {
                            if let Some(idx) = self.param_index(right) {
                                self.record_kind(idx, kind);
                            }
                        }
                    }
                    if let Some((kind, min_id)) = hint_from_expr_static(right) {
                        if min_id <= 1 {
                            if let Some(idx) = self.param_index(left) {
                                self.record_kind(idx, kind);
                            }
                        }
                    }
                }
                self.scan_expr(left);
                self.scan_expr(right);
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.scan_expr(cond);
                self.scan_expr(then_expr);
                self.scan_expr(else_expr);
            }
            Expr::Call { name, args } => {
                for (i, arg) in args.iter().enumerate() {
                    if let Some(pidx) = self.param_index(arg) {
                        let (builtin_hint, _) = call_arg_asset_hint_with_args(name, args, i);
                        if let Some(kind) = builtin_hint.or_else(|| self.existing.get(name, i)) {
                            self.record_kind(pidx, kind);
                        }
                    }
                    self.scan_expr(arg);
                }
            }
            Expr::CallExpr { callee, args } | Expr::NewObject { ctor: callee, args } => {
                self.scan_expr(callee);
                for a in args {
                    self.scan_expr(a);
                }
            }
            Expr::ArrayLiteral(items) => {
                for e in items {
                    self.scan_expr(e);
                }
            }
            Expr::StructLiteral { fields } => {
                for (_, v) in fields {
                    self.scan_expr(v);
                }
            }
            Expr::PreInc(v) | Expr::PreDec(v) | Expr::PostInc(v) | Expr::PostDec(v) => {
                if let Some(idx) = self.param_index(&Expr::Var((**v).clone())) {
                    self.poison(idx);
                }
                self.scan_varref(v);
            }
            Expr::FunctionExpr { .. } => {}
            _ => {}
        }
    }
}

/// Runs AST-level asset type resolution and GameMaker LTS 2026 compatibility transformations.
/// Unlike UTMT's post-decompile regex patches, every rewrite here operates structurally on the AST.
pub fn resolve_and_transform(
    stmts: Vec<Stmt>,
    assets: &AssetIndex,
    target: TargetPlatform,
) -> Vec<Stmt> {
    resolve_and_transform_with_hints(stmts, assets, target, None)
}

/// Same as `resolve_and_transform`, additionally using inter-procedurally inferred script parameter hints.
pub fn resolve_and_transform_with_hints(
    stmts: Vec<Stmt>,
    assets: &AssetIndex,
    target: TargetPlatform,
    hints: Option<&ScriptParamHints>,
) -> Vec<Stmt> {
    let mut pass = ResolverPass {
        assets,
        target,
        hints,
    };
    pass.transform_stmts(stmts)
}

struct ResolverPass<'a> {
    assets: &'a AssetIndex,
    target: TargetPlatform,
    hints: Option<&'a ScriptParamHints>,
}

impl<'a> ResolverPass<'a> {
    fn transform_stmts(&mut self, stmts: Vec<Stmt>) -> Vec<Stmt> {
        stmts.into_iter().map(|s| self.transform_stmt(s)).collect()
    }

    fn transform_stmt(&mut self, stmt: Stmt) -> Stmt {
        match stmt {
            Stmt::Assign { target, op, value } => {
                let target = self.transform_varref(target);
                let (expected, min_id) = expected_kind_for_varref_static(&target)
                    .map(|(k, m)| (Some(k), m))
                    .unwrap_or((None, 1));
                let mut value = self.transform_expr_min(value, expected, min_id);
                // Strict LTS 2026 rule: never turn literal 0 into Asset[0] on assignment.
                if op == AssignOp::Assign {
                    value = self.rewrite_room_arithmetic(value);
                }
                Stmt::Assign { target, op, value }
            }
            Stmt::VarDecl { name, init } => {
                let (expected, min_id) = expected_kind_for_var_name_static(&name)
                    .map(|(k, m)| (Some(k), m))
                    .unwrap_or((None, 1));
                let init = init.map(|e| self.transform_expr_min(e, expected, min_id));
                Stmt::VarDecl { name, init }
            }
            Stmt::StaticDecl { name, init } => {
                let (expected, min_id) = expected_kind_for_var_name_static(&name)
                    .map(|(k, m)| (Some(k), m))
                    .unwrap_or((None, 1));
                let init = self.transform_expr_min(init, expected, min_id);
                Stmt::StaticDecl { name, init }
            }
            Stmt::Expr(expr) => {
                if let Expr::Call { ref name, ref args } = expr {
                    // Windows-only API: stub out on Linux / Universal targets
                    if name == "window_enable_borderless_fullscreen"
                        && matches!(
                            self.target,
                            TargetPlatform::Universal | TargetPlatform::Linux | TargetPlatform::Html5
                        )
                    {
                        return Stmt::Comment(
                            "window_enable_borderless_fullscreen disabled on non-Windows".into(),
                        );
                    }
                    // LTS 2026 rewrite: `object_set_persistent(id, val)` -> `persistent = val`
                    if name == "object_set_persistent" && args.len() == 2 {
                        if matches!(
                            &args[0],
                            Expr::Var(VarRef::Simple { name: n, .. }) if n == "id"
                        ) {
                            let val = self.transform_expr(args[1].clone(), None, false);
                            return Stmt::Assign {
                                target: VarRef::Simple {
                                    scope: Scope::Implicit,
                                    name: "persistent".into(),
                                },
                                op: AssignOp::Assign,
                                value: val,
                            };
                        }
                    }
                    // LTS 2026 rewrite: guard `sprite_delete(s)` with `if (sprite_exists(s))`
                    if name == "sprite_delete" && args.len() == 1 {
                        let spr =
                            self.transform_expr(args[0].clone(), Some(AssetKind::Sprite), false);
                        return Stmt::If {
                            cond: Expr::Call {
                                name: "sprite_exists".into(),
                                args: vec![spr.clone()],
                            },
                            then_body: vec![Stmt::Expr(Expr::Call {
                                name: "sprite_delete".into(),
                                args: vec![spr],
                            })],
                            else_body: Vec::new(),
                        };
                    }
                }
                Stmt::Expr(self.transform_expr(expr, None, false))
            }
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => Stmt::If {
                cond: self.transform_expr(cond, None, false),
                then_body: self.transform_stmts(then_body),
                else_body: self.transform_stmts(else_body),
            },
            Stmt::While { cond, body } => Stmt::While {
                cond: self.transform_expr(cond, None, false),
                body: self.transform_stmts(body),
            },
            Stmt::DoUntil { body, cond } => Stmt::DoUntil {
                body: self.transform_stmts(body),
                cond: self.transform_expr(cond, None, false),
            },
            Stmt::Repeat { count, body } => Stmt::Repeat {
                count: self.transform_expr(count, None, false),
                body: self.transform_stmts(body),
            },
            Stmt::For {
                init,
                cond,
                step,
                body,
            } => Stmt::For {
                init: init.map(|s| Box::new(self.transform_stmt(*s))),
                cond: cond.map(|e| self.transform_expr(e, None, false)),
                step: step.map(|s| Box::new(self.transform_stmt(*s))),
                body: self.transform_stmts(body),
            },
            Stmt::Switch { expr, cases } => {
                let expr = self.transform_expr(expr, None, false);
                let case_kind = match &expr {
                    Expr::Var(VarRef::Simple { name, .. }) if name == "room" => {
                        Some(AssetKind::Room)
                    }
                    Expr::Var(VarRef::Simple { name, .. }) if name == "sprite_index" => {
                        Some(AssetKind::Sprite)
                    }
                    Expr::Var(VarRef::Simple { name, .. }) if name == "object_index" => {
                        Some(AssetKind::Object)
                    }
                    _ => None,
                };
                let is_os_type = matches!(
                    &expr,
                    Expr::Var(VarRef::Simple { name, .. }) if name == "os_type"
                );
                let mut cases: Vec<SwitchCase> = cases
                    .into_iter()
                    .map(|c| SwitchCase {
                        labels: c
                            .labels
                            .into_iter()
                            .map(|l| l.map(|e| self.transform_expr(e, case_kind, true)))
                            .collect(),
                        body: self.transform_stmts(c.body),
                    })
                    .collect();

                // On Universal / Linux targets, ensure `os_linux` shares `os_macosx` branch if not already handled
                if is_os_type
                    && matches!(self.target, TargetPlatform::Universal | TargetPlatform::Linux)
                {
                    let has_linux = cases.iter().any(|c| {
                        c.labels.iter().any(|l| {
                            matches!(
                                l,
                                Some(Expr::Var(VarRef::Simple { name, .. })) if name == "os_linux"
                            ) || matches!(l, Some(Expr::Int(6)))
                        })
                    });
                    if !has_linux {
                        for c in &mut cases {
                            let has_macos = c.labels.iter().any(|l| {
                                matches!(
                                    l,
                                    Some(Expr::Var(VarRef::Simple { name, .. })) if name == "os_macosx"
                                ) || matches!(l, Some(Expr::Int(1)))
                            });
                            if has_macos {
                                c.labels.push(Some(Expr::Var(VarRef::Simple {
                                    scope: Scope::Builtin,
                                    name: "os_linux".into(),
                                })));
                                break;
                            }
                        }
                    }
                }
                Stmt::Switch { expr, cases }
            }
            Stmt::With { target, body } => {
                let mut target = self.transform_expr(target, Some(AssetKind::Object), true);
                // LTS 2026 rewrite: `with (moveall[i].object_index)` -> `with (moveall[i])`
                if let Expr::Var(VarRef::Field {
                    target: inner,
                    name,
                }) = &target
                {
                    if name == "object_index" {
                        if let Expr::Var(VarRef::Index { target: arr, .. }) = inner.as_ref() {
                            if matches!(
                                arr.as_ref(),
                                Expr::Var(VarRef::Simple { name: an, .. }) if an == "moveall"
                            ) {
                                target = (**inner).clone();
                            }
                        }
                    }
                }
                Stmt::With {
                    target,
                    body: self.transform_stmts(body),
                }
            }
            Stmt::TryCatch {
                try_body,
                catch_var,
                catch_body,
                finally_body,
            } => Stmt::TryCatch {
                try_body: self.transform_stmts(try_body),
                catch_var,
                catch_body: self.transform_stmts(catch_body),
                finally_body: self.transform_stmts(finally_body),
            },
            Stmt::Return(expr) => Stmt::Return(expr.map(|e| self.transform_expr(e, None, false))),
            Stmt::Throw(expr) => Stmt::Throw(self.transform_expr(expr, None, false)),
            Stmt::Delete(expr) => Stmt::Delete(self.transform_expr(expr, None, false)),
            Stmt::FunctionDecl {
                name,
                params,
                is_constructor,
                parent_call,
                body,
            } => Stmt::FunctionDecl {
                name,
                params,
                is_constructor,
                parent_call: parent_call.map(|(p, args)| {
                    (
                        p,
                        args.into_iter()
                            .map(|a| self.transform_expr(a, None, false))
                            .collect(),
                    )
                }),
                body: self.transform_stmts(body),
            },
            other => other,
        }
    }

    fn transform_varref(&mut self, v: VarRef) -> VarRef {
        match v {
            VarRef::Simple { scope, name } => VarRef::Simple { scope, name },
            VarRef::Field { target, name } => {
                let target = self.transform_expr(*target, Some(AssetKind::Object), false);
                VarRef::Field {
                    target: Box::new(target),
                    name,
                }
            }
            VarRef::Index {
                target,
                indices,
                accessor,
            } => VarRef::Index {
                target: Box::new(self.transform_expr(*target, None, false)),
                indices: indices
                    .into_iter()
                    .map(|i| self.transform_expr(i, None, false))
                    .collect(),
                accessor,
            },
        }
    }

    fn transform_expr(
        &mut self,
        expr: Expr,
        expected: Option<AssetKind>,
        allow_zero: bool,
    ) -> Expr {
        let min_id = if allow_zero { 0 } else { 1 };
        self.transform_expr_min(expr, expected, min_id)
    }

    fn transform_expr_min(
        &mut self,
        expr: Expr,
        expected: Option<AssetKind>,
        min_id: i64,
    ) -> Expr {
        match expr {
            Expr::Int(v) => {
                // First check raw room instance IDs (>= 100000)
                if v >= 100_000 && v <= i64::from(u32::MAX) {
                    if let Some(name) = self.assets.instance_name(v as u32) {
                        return Expr::InstRef {
                            id: v as u32,
                            name: name.to_string(),
                        };
                    }
                }
                if let Some(kind) = expected {
                    if v >= min_id && v >= 0 {
                        if let Some(name) = self.assets.resolve_asset(kind, v as usize) {
                            return Expr::AssetRef {
                                kind,
                                id: v as usize,
                                name: name.to_string(),
                            };
                        }
                    }
                }
                Expr::Int(v)
            }
            Expr::String(s) => {
                // Normalize backslashes in relative file paths on Universal / Linux / HTML5
                if matches!(
                    self.target,
                    TargetPlatform::Universal | TargetPlatform::Linux | TargetPlatform::Html5
                ) && is_relative_datafile_path(&s)
                {
                    Expr::String(s.replace('\\', "/"))
                } else {
                    Expr::String(s)
                }
            }
            Expr::Var(v) => Expr::Var(self.transform_varref(v)),
            Expr::Unary { op, expr } => Expr::Unary {
                op,
                expr: Box::new(self.transform_expr(*expr, None, false)),
            },
            Expr::Binary { op, left, right } => {
                // Handle `room == N` / `room != N`, `sprite_index == N`, `object_index == N`
                let (left_hint, left_min) = if matches!(op, BinOp::Eq | BinOp::Neq) {
                    hint_from_expr_static(&left)
                        .map(|(k, m)| (Some(k), m))
                        .unwrap_or((None, 1))
                } else {
                    (None, 1)
                };
                let (right_hint, right_min) = if matches!(op, BinOp::Eq | BinOp::Neq) {
                    hint_from_expr_static(&right)
                        .map(|(k, m)| (Some(k), m))
                        .unwrap_or((None, 1))
                } else {
                    (None, 1)
                };
                let left = self.transform_expr_min(*left, right_hint, right_min);
                let right = self.transform_expr_min(*right, left_hint, left_min);
                let bin = Expr::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                };
                self.rewrite_room_arithmetic(bin)
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let cond = self.transform_expr(*cond, None, false);
                // Pattern: `instance_exists(obj_foo) ? 196 : instance_create(0, 0, obj_foo)`
                let branch_hint = expected.or_else(|| {
                    if let Expr::Call { ref name, .. } = cond {
                        if matches!(name.as_str(), "instance_exists" | "i_ex") {
                            return Some(AssetKind::Object);
                        }
                    }
                    None
                });
                let then_expr = self.transform_expr(*then_expr, branch_hint, false);
                let else_expr = self.transform_expr(*else_expr, branch_hint, false);
                Expr::Ternary {
                    cond: Box::new(cond),
                    then_expr: Box::new(then_expr),
                    else_expr: Box::new(else_expr),
                }
            }
            Expr::Call { name, args } => {
                if name == "window_get_borderless_fullscreen"
                    && matches!(
                        self.target,
                        TargetPlatform::Universal | TargetPlatform::Linux | TargetPlatform::Html5
                    )
                {
                    return Expr::Bool(false);
                }
                let args = self.transform_call_args(&name, args);
                Expr::Call { name, args }
            }
            Expr::CallExpr { callee, args } => Expr::CallExpr {
                callee: Box::new(self.transform_expr(*callee, None, false)),
                args: args
                    .into_iter()
                    .map(|a| self.transform_expr(a, None, false))
                    .collect(),
            },
            Expr::NewObject { ctor, args } => Expr::NewObject {
                ctor: Box::new(self.transform_expr(*ctor, None, false)),
                args: args
                    .into_iter()
                    .map(|a| self.transform_expr(a, None, false))
                    .collect(),
            },
            Expr::ArrayLiteral(items) => Expr::ArrayLiteral(
                items
                    .into_iter()
                    .map(|e| self.transform_expr(e, None, false))
                    .collect(),
            ),
            Expr::StructLiteral { fields } => Expr::StructLiteral {
                fields: fields
                    .into_iter()
                    .map(|(k, v)| {
                        let (hint, min_id) = expected_kind_for_var_name_static(&k)
                            .map(|(kind, m)| (Some(kind), m))
                            .unwrap_or((None, 1));
                        (k, self.transform_expr_min(v, hint, min_id))
                    })
                    .collect(),
            },
            Expr::FunctionExpr {
                name,
                params,
                is_constructor,
                parent_call,
                body,
            } => Expr::FunctionExpr {
                name,
                params,
                is_constructor,
                parent_call,
                body: self.transform_stmts(body),
            },
            Expr::PreInc(v) => Expr::PreInc(Box::new(self.transform_varref(*v))),
            Expr::PreDec(v) => Expr::PreDec(Box::new(self.transform_varref(*v))),
            Expr::PostInc(v) => Expr::PostInc(Box::new(self.transform_varref(*v))),
            Expr::PostDec(v) => Expr::PostDec(Box::new(self.transform_varref(*v))),
            other => other,
        }
    }

    fn transform_call_args(&mut self, func: &str, args: Vec<Expr>) -> Vec<Expr> {
        // Special multi-argument patterns:
        // 1. `c_mus2("loopsfx", sid, ...)` -> arg 1 is Sound
        let is_c_mus2_loopsfx = func == "c_mus2"
            && args
                .first()
                .is_some_and(|a| matches!(a, Expr::String(s) if s == "loopsfx" || s == "sfx"));
        // 2. `ds_map_set/add(*sprite_map*, key, spr_id)` -> arg 2 is Sprite
        let is_sprite_map = matches!(func, "ds_map_set" | "ds_map_add")
            && args.first().is_some_and(|a| {
                matches!(a, Expr::Var(VarRef::Simple { name, .. }) if name.contains("sprite_map"))
            });
        // 3. `scr_script_delayed(snd_*, delay, SND_ID, ...)` -> arg 2 is Sound
        let is_delayed_snd = func == "scr_script_delayed"
            && args.first().is_some_and(|a| {
                matches!(a, Expr::Var(VarRef::Simple { name, .. }) if name.starts_with("snd_"))
            });

        let arg_hints: Vec<(Option<AssetKind>, bool)> = (0..args.len())
            .map(|idx| {
                if is_c_mus2_loopsfx && idx == 1 {
                    (Some(AssetKind::Sound), true)
                } else if is_sprite_map && idx == 2 {
                    (Some(AssetKind::Sprite), true)
                } else if is_delayed_snd && idx == 2 {
                    (Some(AssetKind::Sound), true)
                } else {
                    let (builtin_hint, az) = call_arg_asset_hint_with_args(func, &args, idx);
                    if builtin_hint.is_some() {
                        (builtin_hint, az)
                    } else if let Some(inferred) = self.hints.and_then(|h| h.get(func, idx)) {
                        // Inferred user script params never turn literal 0 into Asset[0]
                        (Some(inferred), false)
                    } else {
                        (None, false)
                    }
                }
            })
            .collect();

        args.into_iter()
            .zip(arg_hints)
            .map(|(arg, (hint, allow_zero))| self.transform_expr(arg, hint, allow_zero))
            .collect()
    }

    /// LTS 2026: `room + N` -> `room_next(room)` (N times), `room - N` -> `room_previous(room)` (N times).
    fn rewrite_room_arithmetic(&self, expr: Expr) -> Expr {
        if let Expr::Binary { op, left, right } = &expr {
            let is_room = matches!(
                left.as_ref(),
                Expr::Var(VarRef::Simple { name, .. }) if name == "room"
            );
            if is_room && matches!(op, BinOp::Add | BinOp::Sub) {
                if let Expr::Int(n) = right.as_ref() {
                    if *n >= 1 && *n <= 8 {
                        let fn_name = if *op == BinOp::Add {
                            "room_next"
                        } else {
                            "room_previous"
                        };
                        let mut acc = (**left).clone();
                        for _ in 0..*n {
                            acc = Expr::Call {
                                name: fn_name.into(),
                                args: vec![acc],
                            };
                        }
                        return acc;
                    }
                }
            }
        }
        expr
    }
}

/// Returns `(AssetKind, min_id)` for known asset-typed variable references.
fn expected_kind_for_varref_static(v: &VarRef) -> Option<(AssetKind, i64)> {
    match v {
        VarRef::Simple { name, .. } | VarRef::Field { name, .. } => {
            expected_kind_for_var_name_static(name)
        }
        VarRef::Index { target, .. } => match target.as_ref() {
            Expr::Var(inner) => expected_kind_for_varref_static(inner),
            _ => None,
        },
    }
}

/// Returns `(AssetKind, min_id)` where `min_id` prevents low sentinel/state integers from being
/// mis-resolved as asset IDs.
fn expected_kind_for_var_name_static(name: &str) -> Option<(AssetKind, i64)> {
    match name {
        "sprite_index"
        | "mask_index"
        | "hurtsprite"
        | "idlesprite"
        | "sparedsprite"
        | "actsprite"
        | "defeatsprite" => Some((AssetKind::Sprite, 1)),
        "object_index"
        | "targetObject"
        | "remTargetObject"
        | "childBullet"
        | "bulletObject"
        | "collisionObject" => Some((AssetKind::Object, 1)),
        // Common object-holder local/instance vars (threshold >= 10 avoids small state flags 0..9)
        "controller" | "_sbw" | "street" | "creator" | "bucket" | "animator" => {
            Some((AssetKind::Object, 10))
        }
        "room" | "nextroom" => Some((AssetKind::Room, 1)),
        "path_index" => Some((AssetKind::Path, 1)),
        _ => None,
    }
}

fn hint_from_expr_static(expr: &Expr) -> Option<(AssetKind, i64)> {
    match expr {
        Expr::Var(v) => expected_kind_for_varref_static(v),
        _ => None,
    }
}

/// Resolves asset hints for calls whose argument types depend on a leading command string
/// (such as DELTARUNE's `c_cmd("soundplay", sid, ...)` / `c_cmd_x("jumpsprite", ...)`),
/// falling back to `call_arg_asset_hint`.
fn call_arg_asset_hint_with_args(func: &str, args: &[Expr], idx: usize) -> (Option<AssetKind>, bool) {
    if matches!(func, "c_cmd" | "c_cmd_x") {
        if let Some(Expr::String(cmd)) = args.first() {
            let hit = match (cmd.as_str(), idx) {
                ("soundplay", 1) => Some((AssetKind::Sound, true)),
                ("sprite", 1) => Some((AssetKind::Sprite, true)),
                ("tenna", 2)
                    if matches!(args.get(1), Some(Expr::String(sub)) if sub == "sprite") =>
                {
                    Some((AssetKind::Sprite, true))
                }
                ("msgcmd", 2)
                    if matches!(args.get(1), Some(Expr::String(sub)) if sub == "sprite") =>
                {
                    Some((AssetKind::Sprite, true))
                }
                ("jumpsprite", 5 | 6) => Some((AssetKind::Sprite, false)),
                ("instancecreate", 3) => Some((AssetKind::Object, false)),
                ("actortoobject" | "depthobject" | "arg_objectxy", 1) => {
                    Some((AssetKind::Object, false))
                }
                _ => None,
            };
            if let Some((kind, az)) = hit {
                return (Some(kind), az);
            }
        }
    }
    call_arg_asset_hint(func, idx)
}

/// Maps known GameMaker built-in and DELTARUNE helper function parameters to `(AssetKind, allow_zero)`.
fn call_arg_asset_hint(func: &str, idx: usize) -> (Option<AssetKind>, bool) {
    match (func, idx) {
        // Object arguments
        (
            "instance_exists"
            | "i_ex"
            | "instance_number"
            | "instance_destroy"
            | "instance_find"
            | "instance_nearest"
            | "instance_furthest"
            | "object_get_name"
            | "object_get_sprite"
            | "object_get_parent"
            | "object_exists"
            | "c_panobj"
            | "scr_pan_to_obj"
            | "c_var_instance"
            | "c_var_lerp_instance"
            | "c_actortoobject"
            | "c_walktoobject"
            | "c_depthobject"
            | "c_arg_objectxy"
            | "c_script_instance",
            0,
        ) => (Some(AssetKind::Object), false),
        ("c_delaywalktoobject", 1) => (Some(AssetKind::Object), false),
        (
            "instance_create"
            | "c_instance"
            | "place_meeting"
            | "instance_place"
            | "position_meeting"
            | "instance_position",
            2,
        ) => (Some(AssetKind::Object), false),
        ("instance_create_depth" | "instance_create_layer", 3) => (Some(AssetKind::Object), true),
        ("scr_monster_add", 1) | ("scr_monster_change", 2) => (Some(AssetKind::Object), true),

        // Sprite arguments
        (
            "draw_sprite"
            | "draw_sprite_ext"
            | "draw_sprite_part"
            | "draw_sprite_part_ext"
            | "draw_sprite_stretched"
            | "draw_sprite_stretched_ext"
            | "draw_sprite_tiled"
            | "draw_sprite_tiled_ext"
            | "draw_sprite_pos"
            | "draw_sprite_general"
            | "draw_background"
            | "draw_background_ext"
            | "draw_background_part"
            | "draw_background_tiled"
            | "sprite_get_width"
            | "sprite_get_height"
            | "sprite_get_number"
            | "sprite_get_xoffset"
            | "sprite_get_yoffset"
            | "sprite_get_texture"
            | "sprite_exists"
            | "sprite_delete"
            | "c_sprite"
            | "c_spriteimage"
            | "c_spritenext"
            | "c_tenna_sprite",
            0,
        ) => (Some(AssetKind::Sprite), true),
        ("c_sel_sprite" | "c_sel_spriteimage" | "c_sel_spritenext", 1) => {
            (Some(AssetKind::Sprite), true)
        }
        ("c_actorsetsprites", 1..=4) | ("c_jump_sprite", 4 | 5) => {
            (Some(AssetKind::Sprite), false)
        }

        // Sound arguments
        (
            "audio_play_sound"
            | "audio_play_sound_at"
            | "audio_stop_sound"
            | "audio_is_playing"
            | "audio_sound_gain"
            | "audio_sound_pitch"
            | "audio_sound_length"
            | "snd_play"
            | "snd_play_x"
            | "snd_play_pitch"
            | "snd_loop"
            | "snd_stop"
            | "snd_is_playing"
            | "snd_volume"
            | "snd_pitch"
            | "c_soundplay"
            | "c_sndplay"
            | "c_snd_play"
            | "c_soundplay_x"
            | "c_sndplay_x"
            | "c_snd_play_x"
            | "c_soundplay_wait"
            | "c_playsound_wait"
            | "c_wait_soundlength",
            0,
        ) => (Some(AssetKind::Sound), true),

        // Room arguments
        ("room_goto" | "room_exists" | "room_get_name" | "room_next" | "room_previous", 0) => {
            (Some(AssetKind::Room), true)
        }

        // Shader arguments
        (
            "shader_set"
            | "shader_get_uniform"
            | "shader_get_sampler_index"
            | "pal_swap_init_system",
            0,
        ) => (Some(AssetKind::Shader), true),

        // Font arguments
        ("draw_set_font" | "font_exists" | "font_get_name" | "font_get_size", 0) => {
            (Some(AssetKind::Font), true)
        }

        // Path arguments
        ("path_start" | "path_exists" | "path_get_length" | "path_get_x" | "path_get_y", 0) => {
            (Some(AssetKind::Path), true)
        }

        // Animation Curve arguments
        ("animcurve_get" | "animcurve_exists" | "animcurve_get_channel" | "animcurve_get_channel_index", 0) => {
            (Some(AssetKind::AnimCurve), true)
        }

        _ => (None, false),
    }
}

fn is_relative_datafile_path(s: &str) -> bool {
    if !s.contains('\\') || s.contains('\n') || s.contains(' ') {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    lower.ends_with(".ogg")
        || lower.ends_with(".wav")
        || lower.ends_with(".json")
        || lower.ends_with(".txt")
        || lower.ends_with(".ini")
        || lower.ends_with(".png")
        || lower.starts_with("mus\\")
        || lower.starts_with("lang\\")
        || lower.starts_with("vid\\")
}
