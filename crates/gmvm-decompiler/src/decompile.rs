use crate::assets::{AssetIndex, AssetKind};
use crate::ast::{AccessorKind, AssignOp, BinOp, Expr, Scope, Stmt, SwitchCase, UnaryOp, VarRef};
use gmvm_core::Result;
use gmvm_core::bytecode::{Instruction, Opcode, Type};
use gmvm_core::program::Program;
use std::collections::BTreeSet;

/// Entry point: decompile a single `CODE` entry into a list of GML statements.
pub fn decompile_code(program: &Program, assets: &AssetIndex, code_id: usize) -> Result<Vec<Stmt>> {
    let mut ctx = DecompilerCtx::new(program, assets, code_id);
    ctx.decompile_root()
}

#[derive(Clone, Debug)]
struct StackItem {
    expr: Expr,
    ty: Type,
}

#[derive(Clone, Copy, Debug)]
struct LoopContext {
    break_target: usize,
    continue_target: Option<usize>,
}

struct DecompilerCtx<'a> {
    program: &'a Program,
    assets: &'a AssetIndex,
    code_id: usize,
    insns: &'a [Instruction],
    start: usize,
    len: usize,
    stack: Vec<StackItem>,
    loops: Vec<LoopContext>,
    /// Local variable names referenced in this code entry (for `var` declarations).
    locals_used: BTreeSet<String>,
    /// Named parameters (if this code entry is a GMS2.3+ function with `arg0..` or `arguments`).
    recursion_depth: usize,
}

impl<'a> DecompilerCtx<'a> {
    fn new(program: &'a Program, assets: &'a AssetIndex, code_id: usize) -> Self {
        let code = &program.codes[code_id];
        let (start, end) = assets.code_ranges[code_id];
        let insns = &program.bodies[code.body].instructions[start..end];
        Self {
            program,
            assets,
            code_id,
            insns,
            start,
            len: insns.len(),
            stack: Vec::with_capacity(32),
            loops: Vec::new(),
            locals_used: BTreeSet::new(),
            recursion_depth: 0,
        }
    }

    fn new_child(
        program: &'a Program,
        assets: &'a AssetIndex,
        code_id: usize,
        recursion_depth: usize,
    ) -> Self {
        let mut ctx = Self::new(program, assets, code_id);
        ctx.recursion_depth = recursion_depth;
        ctx
    }

    fn local_target(&self, ins: &Instruction) -> Option<usize> {
        let t = ins.target?;
        if t < self.start {
            return None;
        }
        Some((t - self.start).min(self.len))
    }

    fn decompile_root(&mut self) -> Result<Vec<Stmt>> {
        if self.len == 0 {
            return Ok(Vec::new());
        }
        let mut stmts = self.decompile_range(0, self.len)?;
        // Drain any leftover expressions on stack (should be empty for clean code)
        while let Some(item) = self.stack.pop() {
            if !is_noop_expr(&item.expr) {
                stmts.push(Stmt::Expr(item.expr));
            }
        }
        stmts = post_process_stmts(stmts, &self.locals_used);
        Ok(stmts)
    }

    fn push(&mut self, expr: Expr, ty: Type) {
        self.stack.push(StackItem { expr, ty });
    }

    fn pop(&mut self) -> Expr {
        self.stack.pop().map(|s| s.expr).unwrap_or(Expr::Undefined)
    }

    fn stack_boundary(&self, end: usize, target_bytes: usize) -> usize {
        let mut bytes = 0usize;
        let mut idx = end;
        while idx > 0 && bytes < target_bytes {
            idx -= 1;
            bytes += self.stack[idx].ty.width();
        }
        idx
    }

    fn symbol_name(&self, ins: &Instruction) -> String {
        self.program
            .symbol_name(ins)
            .unwrap_or("unknown")
            .to_string()
    }

    fn scope_from_immediate(&self, imm: i16) -> Scope {
        match imm {
            -1 => Scope::Implicit,
            -2 => Scope::Other,
            -3 => Scope::All,
            -4 => Scope::Noone,
            -5 => Scope::Global,
            -6 => Scope::Builtin,
            -7 => Scope::Local,
            -15 => Scope::Static,
            -16 => Scope::Arg,
            id if id >= 0 => {
                let uid = id as usize;
                let name = self
                    .assets
                    .objects
                    .get(uid)
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("object_{uid}"));
                Scope::Object(uid, name)
            }
            _ => Scope::Implicit,
        }
    }

    fn resolve_receiver_expr(&self, expr: Expr) -> Expr {
        match expr {
            Expr::Int(-1) => Expr::Var(VarRef::Simple {
                scope: Scope::Implicit,
                name: "self".into(),
            }),
            Expr::Int(-2) => Expr::Var(VarRef::Simple {
                scope: Scope::Implicit,
                name: "other".into(),
            }),
            Expr::Int(-3) => Expr::Var(VarRef::Simple {
                scope: Scope::Implicit,
                name: "all".into(),
            }),
            Expr::Int(-4) => Expr::Var(VarRef::Simple {
                scope: Scope::Implicit,
                name: "noone".into(),
            }),
            Expr::Int(-5) => Expr::Var(VarRef::Simple {
                scope: Scope::Implicit,
                name: "global".into(),
            }),
            Expr::Int(id) if id >= 100_000 => {
                if let Some(name) = self.assets.instance_name(id as u32) {
                    Expr::InstRef {
                        id: id as u32,
                        name: name.to_string(),
                    }
                } else {
                    Expr::Int(id)
                }
            }
            Expr::Int(id) if id >= 0 => {
                let uid = id as usize;
                if let Some(name) = self.assets.objects.get(uid) {
                    Expr::AssetRef {
                        kind: AssetKind::Object,
                        id: uid,
                        name: name.to_string(),
                    }
                } else {
                    Expr::Int(id)
                }
            }
            other => other,
        }
    }

    /// Recursive structured region decompiler for `insns[lo..hi]`.
    fn decompile_range(&mut self, lo: usize, hi: usize) -> Result<Vec<Stmt>> {
        let mut stmts = Vec::new();
        let mut pc = lo;

        while pc < hi {
            // 1. Check for do..until loop starting at `pc`:
            // Find the outermost backward BranchFalse/BranchTrue targeting `pc` within `(pc..hi)`.
            if let Some(do_end) = self.find_do_until_end(pc, hi) {
                let saved_depth = self.stack.len();
                self.loops.push(LoopContext {
                    break_target: do_end + 1,
                    continue_target: Some(pc),
                });
                // Decompile body + condition up to `do_end` (exclusive of the backward branch itself)
                let mut body = self.decompile_range(pc, do_end)?;
                self.loops.pop();
                let cond = if self.stack.len() > saved_depth {
                    self.pop()
                } else {
                    Expr::Bool(true)
                };
                self.stack.truncate(saved_depth);
                // GMS2 `do { body } until (cond)` branches back on BranchFalse(cond)
                let cond = if self.insns[do_end].opcode == Opcode::BranchTrue {
                    negate_expr(cond)
                } else {
                    cond
                };
                body = strip_trailing_noop(body);
                stmts.push(Stmt::DoUntil { body, cond });
                pc = do_end + 1;
                continue;
            }

            // 2. Check for while loop header starting at `pc`:
            // Look for an unconditional backward `Branch(pc)` at some `back_pc` in `(pc..hi)`.
            if let Some(back_pc) = self.find_while_backedge(pc, hi) {
                let after_loop = back_pc + 1;
                let saved_depth = self.stack.len();
                // Scan forward from `pc` to find the loop exit `BranchFalse(after_loop)`
                if let Some((cond_branch, cond_expr)) =
                    self.eval_condition_to_branch(pc, back_pc, after_loop)?
                {
                    let loop_cond = if self.insns[cond_branch].opcode == Opcode::BranchTrue {
                        negate_expr(cond_expr)
                    } else {
                        cond_expr
                    };
                    self.loops.push(LoopContext {
                        break_target: after_loop,
                        continue_target: Some(pc),
                    });
                    let body = self.decompile_range(cond_branch + 1, back_pc)?;
                    self.loops.pop();
                    self.stack.truncate(saved_depth);
                    stmts.push(Stmt::While {
                        cond: loop_cond,
                        body,
                    });
                    pc = after_loop;
                    continue;
                } else {
                    // Infinite `while (true)` loop (break-exited)
                    self.stack.truncate(saved_depth);
                    self.loops.push(LoopContext {
                        break_target: after_loop,
                        continue_target: Some(pc),
                    });
                    let body = self.decompile_range(pc, back_pc)?;
                    self.loops.pop();
                    self.stack.truncate(saved_depth);
                    stmts.push(Stmt::While {
                        cond: Expr::Bool(true),
                        body,
                    });
                    pc = after_loop;
                    continue;
                }
            }

            let ins = self.insns[pc];

            // 3. Static initialization block: `isstaticok` (-6) + `BranchTrue(after)` ... `setstatic` (-7)
            if ins.opcode == Opcode::Extended
                && ins.immediate == -6
                && pc + 1 < hi
                && self.insns[pc + 1].opcode == Opcode::BranchTrue
            {
                if let Some(after) = self.local_target(&self.insns[pc + 1]) {
                    if after <= hi && after > pc + 2 {
                        let body = self.decompile_range(pc + 2, after)?;
                        for s in body {
                            match s {
                                Stmt::Assign {
                                    target: VarRef::Simple { name, .. },
                                    op: AssignOp::Assign,
                                    value,
                                } => stmts.push(Stmt::StaticDecl { name, init: value }),
                                other => stmts.push(other),
                            }
                        }
                        pc = after;
                        continue;
                    }
                }
            }

            // 4. Nullish coalescing `??`: `chknullish` (-10) + `BranchFalse(after)` + `Discard` + rhs
            if ins.opcode == Opcode::Extended
                && ins.immediate == -10
                && pc + 2 < hi
                && self.insns[pc + 1].opcode == Opcode::BranchFalse
                && self.insns[pc + 2].opcode == Opcode::Discard
            {
                if let Some(after) = self.local_target(&self.insns[pc + 1]) {
                    if after > pc + 2 && after <= hi {
                        let lhs = self.pop();
                        let saved = self.stack.len();
                        let _ = self.decompile_range(pc + 3, after)?;
                        let rhs = if self.stack.len() > saved {
                            self.pop()
                        } else {
                            Expr::Undefined
                        };
                        self.push(
                            Expr::Binary {
                                op: BinOp::Nullish,
                                left: Box::new(lhs),
                                right: Box::new(rhs),
                            },
                            Type::Variable,
                        );
                        pc = after;
                        continue;
                    }
                }
            }

            // 5. Repeat loop pattern:
            // `Dup; Push(0); Compare(<=); BranchTrue(after_repeat)` where `after_repeat - 1` is `BranchTrue(body)`
            if let Some((after_repeat, body_start, body_end)) = self.match_repeat_loop(pc, hi) {
                let count = self.pop();
                let saved = self.stack.len();
                self.loops.push(LoopContext {
                    break_target: after_repeat,
                    continue_target: Some(body_end),
                });
                let body = self.decompile_range(body_start, body_end)?;
                self.loops.pop();
                self.stack.truncate(saved);
                stmts.push(Stmt::Repeat { count, body });
                pc = after_repeat;
                continue;
            }

            // 6. Switch statement pattern:
            // Chain of `Dup; <case_expr>; Compare(==); BranchTrue(case_body)` ending with `Branch(default)`
            if let Some((switch_stmt, next_pc)) = self.try_decompile_switch(pc, hi)? {
                stmts.push(switch_stmt);
                pc = next_pc;
                continue;
            }

            // 7. `with (target) { ... }` loop (`WithEnter` .. `WithNext`)
            if ins.opcode == Opcode::WithEnter {
                if let Some(after_with) = self.local_target(&ins) {
                    if after_with > pc && after_with <= hi {
                        let raw_target = self.pop_receiver_operand();
                        let target = self.resolve_receiver_expr(raw_target);
                        // Body ends at the matching WithNext at `after_with - 1`
                        let body_end = if after_with > pc + 1
                            && self.insns[after_with - 1].opcode == Opcode::WithNext
                        {
                            after_with - 1
                        } else {
                            after_with
                        };
                        let saved = self.stack.len();
                        self.loops.push(LoopContext {
                            break_target: after_with,
                            continue_target: Some(body_end),
                        });
                        let body = self.decompile_range(pc + 1, body_end)?;
                        self.loops.pop();
                        self.stack.truncate(saved);
                        stmts.push(Stmt::With { target, body });
                        pc = after_with;
                        continue;
                    }
                }
            }

            // 8. `WithNext` with `target == None` (break/return inside `with`)
            if ins.opcode == Opcode::WithNext && ins.target.is_none() {
                // If followed by Branch to enclosing `with` break_target, emit `break;`
                if pc + 1 < hi && self.insns[pc + 1].opcode == Opcode::Branch {
                    if let Some(bt) = self.local_target(&self.insns[pc + 1]) {
                        if self.loops.iter().rev().any(|l| l.break_target == bt) {
                            stmts.push(Stmt::Break);
                            pc += 2;
                            continue;
                        }
                    }
                }
                pc += 1;
                continue;
            }

            // 9. Short-circuit `&&` / `||`
            if matches!(ins.opcode, Opcode::BranchFalse | Opcode::BranchTrue) {
                if let Some((sc_expr, next_pc)) = self.try_decompile_short_circuit(pc, hi)? {
                    self.push(sc_expr, Type::Bool);
                    pc = next_pc;
                    continue;
                }
            }

            // 10. Conditional branch: Ternary `cond ? a : b` OR `if / else`
            if matches!(ins.opcode, Opcode::BranchFalse | Opcode::BranchTrue) {
                if let Some(target) = self.local_target(&ins) {
                    if target > pc && target <= hi {
                        let raw_cond = self.pop();
                        let cond = if ins.opcode == Opcode::BranchTrue {
                            negate_expr(raw_cond)
                        } else {
                            raw_cond
                        };

                        // Check for ternary expression:
                        // `<cond>; Bf(else_pc); <then_expr>; Branch(join_pc); <else_expr>`
                        if let Some((ternary_expr, join_pc)) =
                            self.try_decompile_ternary(pc, target, hi, cond.clone())?
                        {
                            self.push(ternary_expr, Type::Variable);
                            pc = join_pc;
                            continue;
                        }

                        // Standard `if / else`:
                        // Check if `target - 1` is an unconditional forward `Branch(join_pc)`
                        // (making `then` = `pc+1 .. target-1` and `else` = `target .. join_pc`)
                        let has_else = target > pc + 1
                            && self.insns[target - 1].opcode == Opcode::Branch
                            && self
                                .local_target(&self.insns[target - 1])
                                .map(|j| j > target && j <= hi)
                                .unwrap_or(false)
                            && !self.is_loop_control_branch(target - 1);

                        if has_else {
                            let join_pc = self.local_target(&self.insns[target - 1]).unwrap();
                            let saved = self.stack.len();
                            let then_body = self.decompile_range(pc + 1, target - 1)?;
                            self.stack.truncate(saved);
                            let else_body = self.decompile_range(target, join_pc)?;
                            self.stack.truncate(saved);
                            stmts.push(Stmt::If {
                                cond,
                                then_body,
                                else_body,
                            });
                            pc = join_pc;
                            continue;
                        } else {
                            let saved = self.stack.len();
                            let then_body = self.decompile_range(pc + 1, target)?;
                            self.stack.truncate(saved);
                            stmts.push(Stmt::If {
                                cond,
                                then_body,
                                else_body: Vec::new(),
                            });
                            pc = target;
                            continue;
                        }
                    }
                }
            }

            // 11. Unconditional `Branch`: `break`, `continue`, or GMS2.3+ jump over inline child function body
            if ins.opcode == Opcode::Branch {
                if let Some(target) = self.local_target(&ins) {
                    if let Some(lctx) = self.loops.last().copied() {
                        if target == lctx.break_target {
                            stmts.push(Stmt::Break);
                            pc += 1;
                            continue;
                        }
                        if Some(target) == lctx.continue_target {
                            stmts.push(Stmt::Continue);
                            pc += 1;
                            continue;
                        }
                    }
                    // Also check outer loops for break/continue
                    if self.loops.iter().rev().any(|l| l.break_target == target) {
                        stmts.push(Stmt::Break);
                        pc += 1;
                        continue;
                    }
                    if self
                        .loops
                        .iter()
                        .rev()
                        .any(|l| l.continue_target == Some(target))
                    {
                        stmts.push(Stmt::Continue);
                        pc += 1;
                        continue;
                    }
                    // Forward jump over inline function body or dead code
                    if target > pc && target <= hi {
                        pc = target;
                        continue;
                    }
                }
                pc += 1;
                continue;
            }

            // 12. Regular non-branch instruction
            self.step_instruction(ins, &mut stmts)?;
            pc += 1;
        }

        Ok(stmts)
    }

    fn is_loop_control_branch(&self, branch_pc: usize) -> bool {
        if let Some(t) = self.local_target(&self.insns[branch_pc]) {
            self.loops
                .iter()
                .any(|l| l.break_target == t || l.continue_target == Some(t))
        } else {
            false
        }
    }

    fn find_do_until_end(&self, pc: usize, hi: usize) -> Option<usize> {
        // Scan backward from hi-1 to pc+1 for BranchFalse/BranchTrue targeting `pc`
        // Exclude repeat-loop endings (which have `Sub; Dup; Conv; BranchTrue(pc)`).
        for idx in (pc + 1..hi).rev() {
            let ins = self.insns[idx];
            if matches!(ins.opcode, Opcode::BranchFalse | Opcode::BranchTrue) {
                if self.local_target(&ins) == Some(pc) {
                    // Check if this is actually a repeat-loop backedge
                    if ins.opcode == Opcode::BranchTrue
                        && idx >= 3
                        && self.insns[idx - 1].opcode == Opcode::Conv
                        && self.insns[idx - 2].opcode == Opcode::Dup
                        && self.insns[idx - 3].opcode == Opcode::Sub
                    {
                        continue;
                    }
                    return Some(idx);
                }
            }
        }
        None
    }

    fn find_while_backedge(&self, pc: usize, hi: usize) -> Option<usize> {
        for idx in (pc + 1..hi).rev() {
            let ins = self.insns[idx];
            if ins.opcode == Opcode::Branch && self.local_target(&ins) == Some(pc) {
                return Some(idx);
            }
        }
        None
    }

    /// Evaluates a while-loop condition starting at `pc` until the first conditional branch targeting `after_loop`.
    fn eval_condition_to_branch(
        &mut self,
        pc: usize,
        back_pc: usize,
        after_loop: usize,
    ) -> Result<Option<(usize, Expr)>> {
        // Find the first Bf/Bt in [pc..back_pc] whose target is `after_loop`
        let mut cond_br = None;
        for idx in pc..back_pc {
            let ins = self.insns[idx];
            if matches!(ins.opcode, Opcode::BranchFalse | Opcode::BranchTrue)
                && self.local_target(&ins) == Some(after_loop)
            {
                cond_br = Some(idx);
                break;
            }
            // Stop searching if we hit side-effecting stores/returns/withs before any condition branch
            if matches!(
                ins.opcode,
                Opcode::Store | Opcode::Return | Opcode::Exit | Opcode::WithEnter
            ) {
                return Ok(None);
            }
        }
        let cond_br = match cond_br {
            Some(b) => b,
            None => return Ok(None),
        };
        let saved = self.stack.len();
        let stmts = self.decompile_range(pc, cond_br)?;
        if !stmts.is_empty() || self.stack.len() != saved + 1 {
            self.stack.truncate(saved);
            return Ok(None);
        }
        let cond_expr = self.pop();
        Ok(Some((cond_br, cond_expr)))
    }

    fn match_repeat_loop(&self, pc: usize, hi: usize) -> Option<(usize, usize, usize)> {
        // GMS2 repeat pattern:
        // pc+0: Dup
        // pc+1: PushShort(0) or Push(0)
        // pc+2: Compare(<=) (comparison == 2)
        // pc+3: BranchTrue(after_loop_discard)
        // ... body ...
        // body_end: PushShort(1); Sub; Dup; Conv(Bool); BranchTrue(pc+4); Discard
        if pc + 4 >= hi {
            return None;
        }
        if self.insns[pc].opcode != Opcode::Dup {
            return None;
        }
        let p1 = self.insns[pc + 1];
        let is_zero = (p1.opcode == Opcode::PushShort && p1.immediate == 0)
            || (p1.opcode == Opcode::Push && p1.first == Type::Int && p1.operand == 0);
        if !is_zero {
            return None;
        }
        let p2 = self.insns[pc + 2];
        if p2.opcode != Opcode::Compare || p2.comparison != 2 {
            return None;
        }
        let p3 = self.insns[pc + 3];
        if p3.opcode != Opcode::BranchTrue {
            return None;
        }
        let discard_pc = self.local_target(&p3)?;
        if discard_pc >= hi || self.insns[discard_pc].opcode != Opcode::Discard {
            return None;
        }
        if discard_pc < pc + 9 {
            return None;
        }
        // Check tail before discard_pc: PushShort(1)/Push(1); Sub; Dup; Conv; BranchTrue(pc+4)
        let bt_pc = discard_pc - 1;
        if self.insns[bt_pc].opcode == Opcode::BranchTrue
            && self.local_target(&self.insns[bt_pc]) == Some(pc + 4)
            && self.insns[bt_pc - 1].opcode == Opcode::Conv
            && self.insns[bt_pc - 2].opcode == Opcode::Dup
            && self.insns[bt_pc - 3].opcode == Opcode::Sub
        {
            let body_end = bt_pc - 4;
            return Some((discard_pc + 1, pc + 4, body_end));
        }
        None
    }

    fn try_decompile_switch(&mut self, pc: usize, hi: usize) -> Result<Option<(Stmt, usize)>> {
        // Detect GMS2 switch dispatch table starting at `pc`:
        // At least 1 entry of `Dup; <case_expr>; Compare(3 [==]); BranchTrue(case_target)`
        // followed by `Branch(default_or_end)` where `end - 1` is `Discard`.
        if pc + 4 >= hi || self.insns[pc].opcode != Opcode::Dup || self.stack.is_empty() {
            return Ok(None);
        }
        // Probe the dispatch table without mutating self.stack
        let mut cursor = pc;
        let mut raw_cases: Vec<(usize, usize, usize)> = Vec::new(); // (expr_start, cmp_pc, target)
        while cursor + 3 < hi && self.insns[cursor].opcode == Opcode::Dup {
            // Find Compare(3) + BranchTrue within a small expression window (up to 16 insns)
            let mut found = None;
            let limit = (cursor + 20).min(hi - 1);
            for k in cursor + 1..limit {
                let ins = self.insns[k];
                if ins.opcode == Opcode::Compare
                    && ins.comparison == 3
                    && self.insns[k + 1].opcode == Opcode::BranchTrue
                {
                    if let Some(t) = self.local_target(&self.insns[k + 1]) {
                        if t > k + 1 && t <= hi {
                            found = Some((k, t));
                            break;
                        }
                    }
                }
                if matches!(
                    ins.opcode,
                    Opcode::Branch
                        | Opcode::BranchTrue
                        | Opcode::BranchFalse
                        | Opcode::Store
                        | Opcode::Return
                        | Opcode::Exit
                        | Opcode::Discard
                ) {
                    break;
                }
            }
            if let Some((cmp_pc, target)) = found {
                raw_cases.push((cursor + 1, cmp_pc, target));
                cursor = cmp_pc + 2;
            } else {
                break;
            }
        }
        if raw_cases.is_empty() || cursor >= hi || self.insns[cursor].opcode != Opcode::Branch {
            return Ok(None);
        }
        let default_target = match self.local_target(&self.insns[cursor]) {
            Some(t) if t > cursor && t <= hi => t,
            _ => return Ok(None),
        };
        // Find the closing `Discard` of the switch: it's the target of breaks or right after the last case
        // In GMS2, all `break`s jump to a `Discard` instruction (which drops the switched value).
        // Find the maximum target among cases and default_target, and look for `Discard` at or after it.
        let mut max_target = default_target;
        for &(_, _, t) in &raw_cases {
            if t > max_target {
                max_target = t;
            }
        }
        // Find the Discard that terminates this switch
        let mut discard_pc = None;
        // First check if default_target itself is Discard (switch without default)
        if default_target < hi && self.insns[default_target].opcode == Opcode::Discard {
            // Ensure no case target jumps past default_target
            if max_target <= default_target {
                discard_pc = Some(default_target);
            }
        }
        if discard_pc.is_none() {
            // Look for `Branch(d)` inside `[cursor+1..hi]` where `insns[d] == Discard` and `d >= max_target`
            for k in (cursor + 1)..hi {
                if self.insns[k].opcode == Opcode::Branch {
                    if let Some(t) = self.local_target(&self.insns[k]) {
                        if t >= max_target && t < hi && self.insns[t].opcode == Opcode::Discard {
                            discard_pc = Some(t);
                            break;
                        }
                    }
                }
            }
        }
        if discard_pc.is_none() {
            // Fallback: scan forward from max_target for the first Discard
            for k in max_target..hi {
                if self.insns[k].opcode == Opcode::Discard {
                    discard_pc = Some(k);
                    break;
                }
            }
        }
        let discard_pc = match discard_pc {
            Some(d) => d,
            None => return Ok(None),
        };

        // Evaluate the switch expression (already on stack) and each case label expression
        let switch_expr = self.pop();
        let mut label_targets: Vec<(Option<Expr>, usize)> = Vec::with_capacity(raw_cases.len() + 1);
        for (expr_start, cmp_pc, target) in raw_cases {
            let saved = self.stack.len();
            let _ = self.decompile_range(expr_start, cmp_pc)?;
            let label_expr = if self.stack.len() > saved {
                self.pop()
            } else {
                Expr::Int(0)
            };
            self.stack.truncate(saved);
            label_targets.push((Some(label_expr), target));
        }
        if default_target < discard_pc {
            label_targets.push((None, default_target));
        }

        // Collect sorted unique body entry points within [cursor+1 .. discard_pc]
        let mut entries: Vec<usize> = label_targets
            .iter()
            .map(|&(_, t)| t)
            .filter(|&t| t < discard_pc)
            .collect();
        entries.sort_unstable();
        entries.dedup();

        let mut cases = Vec::with_capacity(entries.len());
        self.loops.push(LoopContext {
            break_target: discard_pc,
            continue_target: self.loops.last().and_then(|l| l.continue_target),
        });
        for (i, &entry) in entries.iter().enumerate() {
            let case_end = entries.get(i + 1).copied().unwrap_or(discard_pc);
            let labels: Vec<Option<Expr>> = label_targets
                .iter()
                .filter(|&&(_, t)| t == entry)
                .map(|(e, _)| e.clone())
                .collect();
            let saved = self.stack.len();
            let body = self.decompile_range(entry, case_end)?;
            self.stack.truncate(saved);
            cases.push(SwitchCase { labels, body });
        }
        self.loops.pop();

        Ok(Some((
            Stmt::Switch {
                expr: switch_expr,
                cases,
            },
            discard_pc + 1,
        )))
    }

    fn try_decompile_short_circuit(
        &mut self,
        pc: usize,
        hi: usize,
    ) -> Result<Option<(Expr, usize)>> {
        let ins = self.insns[pc];
        let target = match self.local_target(&ins) {
            Some(t) if t > pc + 1 && t < hi => t,
            _ => return Ok(None),
        };
        // GMS2 short-circuit pattern (supports 2-way and N-way `a && b && c` / `a || b || c`):
        // `&&`: one or more `BranchFalse(push_false); <rhs>; Branch(push_false + 1); [push_false]: Push(false/0)`
        // `||`: one or more `BranchTrue(push_true); <rhs>; Branch(push_true + 1); [push_true]: Push(true/1)`
        let target_ins = self.insns[target];
        let is_false_push = (target_ins.opcode == Opcode::PushShort && target_ins.immediate == 0)
            || (target_ins.opcode == Opcode::Push
                && matches!(target_ins.first, Type::Short | Type::Bool)
                && target_ins.immediate == 0)
            || (target_ins.opcode == Opcode::Push
                && target_ins.first == Type::Int
                && target_ins.operand == 0);
        let is_true_push = (target_ins.opcode == Opcode::PushShort && target_ins.immediate == 1)
            || (target_ins.opcode == Opcode::Push
                && matches!(target_ins.first, Type::Short | Type::Bool)
                && target_ins.immediate != 0)
            || (target_ins.opcode == Opcode::Push
                && target_ins.first == Type::Int
                && target_ins.operand == 1);
        let is_and = ins.opcode == Opcode::BranchFalse && is_false_push;
        let is_or = ins.opcode == Opcode::BranchTrue && is_true_push;
        if !is_and && !is_or {
            return Ok(None);
        }
        // Right before `target` must be `Branch(target + 1)`
        if self.insns[target - 1].opcode != Opcode::Branch
            || self.local_target(&self.insns[target - 1]) != Some(target + 1)
        {
            return Ok(None);
        }
        // Split [pc+1 .. target-1) at any intermediate branches that also target `target` with the same opcode!
        let mut splits = Vec::new();
        for k in (pc + 1)..(target - 1) {
            if self.insns[k].opcode == ins.opcode
                && self.local_target(&self.insns[k]) == Some(target)
            {
                splits.push(k);
            }
        }
        let lhs = self.pop();
        let saved = self.stack.len();
        let op = if is_and { BinOp::And } else { BinOp::Or };
        let mut acc = lhs.clone();
        let mut seg_start = pc + 1;
        splits.push(target - 1);
        for seg_end in splits {
            let stmts = self.decompile_range(seg_start, seg_end)?;
            if !stmts.is_empty() || self.stack.len() != saved + 1 {
                self.stack.truncate(saved);
                self.push(lhs, Type::Bool);
                return Ok(None);
            }
            let rhs = self.pop();
            acc = Expr::Binary {
                op,
                left: Box::new(acc),
                right: Box::new(rhs),
            };
            seg_start = seg_end + 1;
        }
        Ok(Some((acc, target + 1)))
    }

    fn try_decompile_ternary(
        &mut self,
        pc: usize,
        else_pc: usize,
        hi: usize,
        cond: Expr,
    ) -> Result<Option<(Expr, usize)>> {
        if else_pc <= pc + 1 || self.insns[else_pc - 1].opcode != Opcode::Branch {
            return Ok(None);
        }
        let join_pc = match self.local_target(&self.insns[else_pc - 1]) {
            Some(j) if j > else_pc && j <= hi => j,
            _ => return Ok(None),
        };
        // Quick guard: neither arm should contain stores, returns, exits, or loops
        for k in (pc + 1)..join_pc {
            if k == else_pc - 1 {
                continue;
            }
            if matches!(
                self.insns[k].opcode,
                Opcode::Store | Opcode::Return | Opcode::Exit | Opcode::WithEnter
            ) {
                return Ok(None);
            }
        }
        let saved = self.stack.len();
        let then_stmts = self.decompile_range(pc + 1, else_pc - 1)?;
        if !then_stmts.is_empty() || self.stack.len() != saved + 1 {
            self.stack.truncate(saved);
            return Ok(None);
        }
        let then_expr = self.pop();
        let else_stmts = self.decompile_range(else_pc, join_pc)?;
        if !else_stmts.is_empty() || self.stack.len() != saved + 1 {
            self.stack.truncate(saved);
            return Ok(None);
        }
        let else_expr = self.pop();
        Ok(Some((
            Expr::Ternary {
                cond: Box::new(cond),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            join_pc,
        )))
    }

    fn pop_receiver_operand(&mut self) -> Expr {
        let top = self.pop();
        if matches!(top, Expr::Int(-9)) {
            self.pop()
        } else {
            top
        }
    }

    fn step_instruction(&mut self, ins: Instruction, stmts: &mut Vec<Stmt>) -> Result<()> {
        use Opcode::*;
        match ins.opcode {
            Conv => {
                // Keep expression, update its stack type width (promote 0/1 -> false/true on Bool conv)
                if let Some(top) = self.stack.last_mut() {
                    if ins.second == Type::Bool {
                        match top.expr {
                            Expr::Int(0) => top.expr = Expr::Bool(false),
                            Expr::Int(1) => top.expr = Expr::Bool(true),
                            _ => {}
                        }
                    }
                    top.ty = ins.second;
                }
            }
            Neg => {
                let expr = self.pop();
                self.push(
                    Expr::Unary {
                        op: UnaryOp::Neg,
                        expr: Box::new(expr),
                    },
                    ins.first,
                );
            }
            Not => {
                let expr = self.pop();
                let op = if ins.first == Type::Bool {
                    UnaryOp::Not
                } else {
                    UnaryOp::BitNot
                };
                self.push(
                    Expr::Unary {
                        op,
                        expr: Box::new(expr),
                    },
                    ins.first,
                );
            }
            Add | Sub | Mul | Div | Quotient | Mod | And | Or | Xor | Shl | Shr => {
                // In GMS2 VM: right is popped first, then left!
                let right = self.pop();
                let left = self.pop();
                let op = match ins.opcode {
                    Add => BinOp::Add,
                    Sub => BinOp::Sub,
                    Mul => BinOp::Mul,
                    Div => BinOp::Div,
                    Quotient => BinOp::IntDiv,
                    Mod => BinOp::Mod,
                    And => {
                        if ins.first == Type::Bool && ins.second == Type::Bool {
                            BinOp::And
                        } else {
                            BinOp::BitAnd
                        }
                    }
                    Or => {
                        if ins.first == Type::Bool && ins.second == Type::Bool {
                            BinOp::Or
                        } else {
                            BinOp::BitOr
                        }
                    }
                    Xor => BinOp::BitXor,
                    Shl => BinOp::Shl,
                    Shr => BinOp::Shr,
                    _ => unreachable!(),
                };
                self.push(
                    Expr::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    ins.second,
                );
            }
            Compare => {
                let right = self.pop();
                let left = self.pop();
                let op = match ins.comparison {
                    1 => BinOp::Lt,
                    2 => BinOp::Lte,
                    3 => BinOp::Eq,
                    4 => BinOp::Neq,
                    5 => BinOp::Gte,
                    6 => BinOp::Gt,
                    _ => BinOp::Eq,
                };
                self.push(
                    Expr::Binary {
                        op,
                        left: Box::new(left),
                        right: Box::new(right),
                    },
                    Type::Bool,
                );
            }
            Push | PushShort | PushLocal | PushGlobal | PushBuiltin => {
                self.step_push(ins);
            }
            Store => {
                self.step_store(ins, stmts);
            }
            Dup => {
                let size = ins.first.width();
                let end = self.stack.len();
                let top_count = usize::from(ins.extra);
                let below_count = usize::from(ins.comparison & 0x7f) >> 3;
                if below_count != 0 {
                    if top_count != 0 {
                        let middle = self.stack_boundary(end, top_count * size);
                        let start = self.stack_boundary(middle, below_count * size);
                        self.stack[start..end].rotate_left(middle - start);
                    }
                } else {
                    let start = self.stack_boundary(end, (top_count + 1) * size);
                    let cloned: Vec<StackItem> = self.stack[start..end].to_vec();
                    self.stack.extend(cloned);
                }
            }
            Discard => {
                let expr = self.pop();
                if has_side_effects(&expr) {
                    stmts.push(Stmt::Expr(expr));
                }
            }
            Return => {
                let val = self.pop();
                stmts.push(Stmt::Return(Some(val)));
            }
            Exit => {
                stmts.push(Stmt::Exit);
            }
            Call => {
                let argc = ins.immediate.max(0) as usize;
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop());
                }
                let name = self.symbol_name(&ins);
                self.step_call(name, args, stmts)?;
            }
            CallValue => {
                let argc = ins.immediate.max(0) as usize;
                let callee = self.pop();
                let _receiver = self.pop();
                let mut args = Vec::with_capacity(argc);
                for _ in 0..argc {
                    args.push(self.pop());
                }
                self.push(
                    Expr::CallExpr {
                        callee: Box::new(callee),
                        args,
                    },
                    Type::Variable,
                );
            }
            Extended => {
                self.step_extended(ins, stmts);
            }
            Branch | BranchTrue | BranchFalse | WithEnter | WithNext => {
                // Handled in decompile_range
            }
        }
        Ok(())
    }

    fn step_push(&mut self, ins: Instruction) {
        if ins.opcode == Opcode::PushShort {
            self.push(Expr::Int(i64::from(ins.immediate)), Type::Short);
            return;
        }
        match ins.first {
            Type::Real => {
                let f = f64::from_bits(ins.operand);
                self.push(Expr::Float(f), Type::Real);
            }
            Type::Float => {
                let f = f32::from_bits(ins.operand as u32) as f64;
                self.push(Expr::Float(f), Type::Float);
            }
            Type::Long => {
                self.push(Expr::Int(ins.operand as i64), Type::Long);
            }
            Type::Short => {
                self.push(Expr::Int(i64::from(ins.immediate)), Type::Short);
            }
            Type::Bool => {
                self.push(Expr::Bool(ins.immediate != 0), Type::Bool);
            }
            Type::String => {
                let idx = ins.operand as usize;
                let s = self
                    .program
                    .strings
                    .get(idx)
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                self.push(Expr::String(s), Type::String);
            }
            Type::Int | Type::Unsigned => {
                // In GMS2, `push.i <func_sym>` pushes a script/function reference!
                if let Some(sym_name) = self.program.symbol_name(&ins) {
                    self.push(
                        Expr::Var(VarRef::Simple {
                            scope: Scope::Implicit,
                            name: sym_name.to_string(),
                        }),
                        Type::Int,
                    );
                } else {
                    self.push(Expr::Int(i64::from(ins.operand as i32)), Type::Int);
                }
            }
            Type::Variable => {
                let vref = self.read_var_ref(ins);
                self.push(Expr::Var(vref), Type::Variable);
            }
            _ => {
                self.push(Expr::Int(i64::from(ins.operand as i32)), ins.first);
            }
        }
    }

    fn read_var_ref(&mut self, ins: Instruction) -> VarRef {
        let name = self.symbol_name(&ins);
        let access = ins.variable_access();
        let scope = match ins.opcode {
            Opcode::PushLocal => Scope::Local,
            Opcode::PushGlobal => Scope::Global,
            Opcode::PushBuiltin => Scope::Builtin,
            _ => self.scope_from_immediate(ins.immediate),
        };
        if scope == Scope::Local && !name.starts_with("argument") && !name.starts_with("____") {
            self.locals_used.insert(name.clone());
        }
        match access {
            // 0x00/0x10/0x90: Array `target.name[index]`
            0x00 | 0x10 | 0x90 => {
                let index = self.pop();
                let inst = self.pop_receiver_operand();
                let base = self.var_on_instance(inst, scope, name);
                VarRef::Index {
                    target: Box::new(base),
                    indices: vec![index],
                    accessor: AccessorKind::Array,
                }
            }
            // 0x80: StackTop `inst.name` (pops `-9` sentinel + real receiver)
            0x80 => {
                let inst = self.pop_receiver_operand();
                self.var_ref_on_instance(inst, name)
            }
            // 0xa0/0xe0 with immediate == -9 (StackTop receiver on stack)
            0xa0 | 0xe0 if ins.immediate == -9 => {
                let inst = self.pop();
                self.var_ref_on_instance(inst, name)
            }
            // 0xa0: Normal `scope.name` (or `name`)
            _ => VarRef::Simple { scope, name },
        }
    }

    fn var_on_instance(&self, inst: Expr, scope: Scope, name: String) -> Expr {
        match inst {
            Expr::Int(-1) => Expr::Var(VarRef::Simple {
                scope: Scope::Implicit,
                name,
            }),
            Expr::Int(-2) => Expr::Var(VarRef::Simple {
                scope: Scope::Other,
                name,
            }),
            Expr::Int(-5) => Expr::Var(VarRef::Simple {
                scope: Scope::Global,
                name,
            }),
            Expr::Int(-6) => Expr::Var(VarRef::Simple {
                scope: Scope::Implicit,
                name,
            }),
            Expr::Int(-7) => Expr::Var(VarRef::Simple {
                scope: Scope::Local,
                name,
            }),
            Expr::Int(-15) => Expr::Var(VarRef::Simple {
                scope: Scope::Static,
                name,
            }),
            Expr::Int(-16) => Expr::Var(VarRef::Simple {
                scope: Scope::Arg,
                name,
            }),
            Expr::Int(-9) => Expr::Var(VarRef::Simple { scope, name }),
            other => {
                let resolved = self.resolve_receiver_expr(other);
                Expr::Var(VarRef::Field {
                    target: Box::new(resolved),
                    name,
                })
            }
        }
    }

    fn var_ref_on_instance(&self, inst: Expr, name: String) -> VarRef {
        match inst {
            Expr::Int(-1) => VarRef::Simple {
                scope: Scope::Implicit,
                name,
            },
            Expr::Int(-2) => VarRef::Simple {
                scope: Scope::Other,
                name,
            },
            Expr::Int(-5) => VarRef::Simple {
                scope: Scope::Global,
                name,
            },
            Expr::Int(-6) => VarRef::Simple {
                scope: Scope::Implicit,
                name,
            },
            Expr::Int(-7) => VarRef::Simple {
                scope: Scope::Local,
                name,
            },
            Expr::Int(-15) => VarRef::Simple {
                scope: Scope::Static,
                name,
            },
            Expr::Int(-16) => VarRef::Simple {
                scope: Scope::Static,
                name,
            },
            Expr::Int(-9) => {
                // Pop-from-stacktop already handled by caller if needed
                VarRef::Simple {
                    scope: Scope::Implicit,
                    name,
                }
            }
            other => {
                let resolved = self.resolve_receiver_expr(other);
                VarRef::Field {
                    target: Box::new(resolved),
                    name,
                }
            }
        }
    }

    fn step_store(&mut self, ins: Instruction, stmts: &mut Vec<Stmt>) {
        // `pop.e.v` (first == Type::Short) is stack-slot swap matching vm.rs
        if ins.first == Type::Short {
            let top = self.stack.pop().unwrap_or(StackItem {
                expr: Expr::Undefined,
                ty: Type::Variable,
            });
            let next = self.stack.pop().unwrap_or(StackItem {
                expr: Expr::Undefined,
                ty: Type::Variable,
            });
            let index = self.stack.pop().unwrap_or(StackItem {
                expr: Expr::Undefined,
                ty: Type::Variable,
            });
            let receiver = if ins.immediate == 5 {
                None
            } else {
                Some(self.stack.pop().unwrap_or(StackItem {
                    expr: Expr::Undefined,
                    ty: Type::Variable,
                }))
            };
            self.stack.push(top);
            if let Some(r) = receiver {
                self.stack.push(r);
            }
            self.stack.push(index);
            self.stack.push(next);
            return;
        }
        let name = self.symbol_name(&ins);
        let access = ins.variable_access();
        let scope = self.scope_from_immediate(ins.immediate);
        if scope == Scope::Local && !name.starts_with("argument") && !name.starts_with("____") {
            self.locals_used.insert(name.clone());
        }

        // Exact GMS2 VM stack order (matches src/vm.rs `store_variable`):
        // When `first == Type::Int` (compound assignment after Dup), value is on TOP and popped first.
        // Otherwise, receiver/index are on top and value is beneath them.
        let early_value = if ins.first == Type::Int {
            Some(self.pop())
        } else {
            None
        };
        let target = match access {
            0x00 | 0x10 | 0x90 => {
                let index = self.pop();
                let inst = self.pop_receiver_operand();
                let base = self.var_on_instance(inst, scope, name);
                VarRef::Index {
                    target: Box::new(base),
                    indices: vec![index],
                    accessor: AccessorKind::Array,
                }
            }
            0x80 => {
                let inst = self.pop_receiver_operand();
                self.var_ref_on_instance(inst, name)
            }
            0xa0 | 0xe0 if ins.immediate == -9 => {
                let inst = self.pop();
                self.var_ref_on_instance(inst, name)
            }
            _ => VarRef::Simple { scope, name },
        };
        let value = early_value.unwrap_or_else(|| self.pop());

        // Check if this is a top-level function assignment: `foo = function(...) { ... }`
        if let Expr::FunctionExpr {
            name: fn_name,
            params,
            is_constructor,
            parent_call,
            body,
        } = &value
        {
            if let VarRef::Simple {
                scope: Scope::Implicit | Scope::Global | Scope::SelfScope | Scope::Static,
                name: var_name,
            } = &target
            {
                let decl_name = fn_name.clone().unwrap_or_else(|| var_name.clone());
                stmts.push(Stmt::FunctionDecl {
                    name: decl_name,
                    params: params.clone(),
                    is_constructor: *is_constructor,
                    parent_call: parent_call.clone(),
                    body: body.clone(),
                });
                return;
            }
        }

        // Ignore internal compiler temporary stores like `____struct___0 = ...`? Keep them valid if referenced.
        stmts.push(Stmt::Assign {
            target,
            op: AssignOp::Assign,
            value,
        });
    }

    fn step_extended(&mut self, ins: Instruction, stmts: &mut Vec<Stmt>) {
        match ins.immediate {
            -1 => {
                // chkindex: no-op on expression stack
            }
            -2 | -4 => {
                // pushaf / pushac: pop index, pop array, push array[index]
                let index = self.pop();
                let array = self.pop();
                self.push(
                    Expr::Var(VarRef::Index {
                        target: Box::new(array),
                        indices: vec![index],
                        accessor: AccessorKind::Array,
                    }),
                    Type::Variable,
                );
            }
            -3 => {
                // popaf: pop index, pop array, pop value -> array[index] = value
                let index = self.pop();
                let array = self.pop();
                let value = self.pop();
                stmts.push(Stmt::Assign {
                    target: VarRef::Index {
                        target: Box::new(array),
                        indices: vec![index],
                        accessor: AccessorKind::Array,
                    },
                    op: AssignOp::Assign,
                    value,
                });
            }
            -5 => {
                // setowner: pop owner id, discard
                let _ = self.pop();
            }
            -6 => {
                // isstaticok (when not matched as StaticInit block)
                self.push(Expr::Bool(false), Type::Bool);
            }
            -7 => {
                // setstatic
            }
            -8 | -9 => {
                // savearef / restorearef
            }
            -10 => {
                // chknullish
                let top = self
                    .stack
                    .last()
                    .map(|s| s.expr.clone())
                    .unwrap_or(Expr::Undefined);
                self.push(
                    Expr::Binary {
                        op: BinOp::Eq,
                        left: Box::new(top),
                        right: Box::new(Expr::Undefined),
                    },
                    Type::Bool,
                );
            }
            -11 => {
                // pushref: typed asset reference!
                if let Some(sym_name) = self.program.symbol_name(&ins) {
                    self.push(
                        Expr::Var(VarRef::Simple {
                            scope: Scope::Implicit,
                            name: sym_name.to_string(),
                        }),
                        Type::Variable,
                    );
                } else if let Some((kind, id, name)) =
                    self.assets.resolve_pushref(ins.operand as u32)
                {
                    self.push(Expr::AssetRef { kind, id, name }, Type::Variable);
                } else {
                    self.push(Expr::Int(ins.operand as i64), Type::Variable);
                }
            }
            _ => {}
        }
    }

    fn step_call(&mut self, name: String, args: Vec<Expr>, stmts: &mut Vec<Stmt>) -> Result<()> {
        match name.as_str() {
            "@@NewGMLArray@@" => {
                self.push(Expr::ArrayLiteral(args), Type::Variable);
            }
            "@@NewGMLObject@@" => {
                let mut iter = args.into_iter();
                let ctor = match iter.next().unwrap_or(Expr::Undefined) {
                    Expr::Var(VarRef::Simple { scope, name }) => Expr::Var(VarRef::Simple {
                        scope,
                        name: name
                            .strip_prefix("gml_Script_")
                            .unwrap_or(&name)
                            .to_string(),
                    }),
                    other => other,
                };
                let ctor_args: Vec<Expr> = iter.collect();
                // Check if `ctor` is an anonymous struct constructor (`gml_Script_anon_...` with empty args)
                if let Some(struct_expr) = self.try_inline_struct_literal(&ctor, &ctor_args)? {
                    self.push(struct_expr, Type::Variable);
                } else {
                    self.push(
                        Expr::NewObject {
                            ctor: Box::new(ctor),
                            args: ctor_args,
                        },
                        Type::Variable,
                    );
                }
            }
            "@@This@@" => {
                self.push(
                    Expr::Var(VarRef::Simple {
                        scope: Scope::Implicit,
                        name: "self".into(),
                    }),
                    Type::Variable,
                );
            }
            "@@Other@@" => {
                self.push(
                    Expr::Var(VarRef::Simple {
                        scope: Scope::Implicit,
                        name: "other".into(),
                    }),
                    Type::Variable,
                );
            }
            "@@GetInstance@@" => {
                let arg = args.into_iter().next().unwrap_or(Expr::Undefined);
                let resolved = self.resolve_receiver_expr(arg);
                self.push(resolved, Type::Variable);
            }
            "@@GlobalScope@@" => {
                self.push(
                    Expr::Var(VarRef::Simple {
                        scope: Scope::Implicit,
                        name: "global".into(),
                    }),
                    Type::Variable,
                );
            }
            "@@NullObject@@" => {
                self.push(Expr::Undefined, Type::Variable);
            }
            "@@CopyStatic@@" | "@@SetStatic@@" => {
                self.push(Expr::Undefined, Type::Variable);
            }
            "@@throw@@" => {
                let val = args.into_iter().next().unwrap_or(Expr::Undefined);
                stmts.push(Stmt::Throw(val));
                self.push(Expr::Undefined, Type::Variable);
            }
            "@@delete@@" => {
                let val = args.into_iter().next().unwrap_or(Expr::Undefined);
                stmts.push(Stmt::Delete(val));
                self.push(Expr::Undefined, Type::Variable);
            }
            "@@try_hook@@" | "@@try_unhook@@" | "@@finish_catch@@" | "@@finish_finally@@" => {
                self.push(Expr::Undefined, Type::Variable);
            }
            "method" if args.len() == 2 => {
                // Check if args[1] is a nested `gml_Script_*` function in this program!
                if let Some(fn_expr) = self.try_inline_nested_function(&args[1])? {
                    self.push(fn_expr, Type::Variable);
                } else {
                    self.push(Expr::Call { name, args }, Type::Variable);
                }
            }
            // Accessor intrinsics
            "ds_list_find_value" if args.len() == 2 => {
                let mut it = args.into_iter();
                let target = it.next().unwrap();
                let idx = it.next().unwrap();
                self.push(
                    Expr::Var(VarRef::Index {
                        target: Box::new(target),
                        indices: vec![idx],
                        accessor: AccessorKind::List,
                    }),
                    Type::Variable,
                );
            }
            "ds_map_find_value" if args.len() == 2 => {
                let mut it = args.into_iter();
                let target = it.next().unwrap();
                let key = it.next().unwrap();
                self.push(
                    Expr::Var(VarRef::Index {
                        target: Box::new(target),
                        indices: vec![key],
                        accessor: AccessorKind::Map,
                    }),
                    Type::Variable,
                );
            }
            "ds_grid_get" if args.len() == 3 => {
                let mut it = args.into_iter();
                let target = it.next().unwrap();
                let x = it.next().unwrap();
                let y = it.next().unwrap();
                self.push(
                    Expr::Var(VarRef::Index {
                        target: Box::new(target),
                        indices: vec![x, y],
                        accessor: AccessorKind::Grid,
                    }),
                    Type::Variable,
                );
            }
            _ => {
                // Strip `gml_Script_` prefix if calling a script directly
                let clean_name = name
                    .strip_prefix("gml_Script_")
                    .unwrap_or(&name)
                    .to_string();
                self.push(
                    Expr::Call {
                        name: clean_name,
                        args,
                    },
                    Type::Variable,
                );
            }
        }
        Ok(())
    }

    fn try_inline_nested_function(&self, func_ref: &Expr) -> Result<Option<Expr>> {
        if self.recursion_depth >= 8 {
            return Ok(None);
        }
        let sym = match func_ref {
            Expr::Var(VarRef::Simple { name, .. }) => name.as_str(),
            _ => return Ok(None),
        };
        let child_id = match self.program.code_id(sym) {
            Some(id) if id != self.code_id => id,
            _ => return Ok(None),
        };
        // Only inline child entries that belong to the same body or are `gml_Script_` sub-functions
        let child_code = &self.program.codes[child_id];
        if !child_code.name.starts_with("gml_Script_") {
            return Ok(None);
        }
        let mut child_ctx = DecompilerCtx::new_child(
            self.program,
            self.assets,
            child_id,
            self.recursion_depth + 1,
        );
        let body = child_ctx.decompile_root()?;
        let is_anon = child_code.name.contains("anon_") || child_code.name.contains("@");
        let fn_name = if is_anon {
            None
        } else {
            Some(
                child_code
                    .name
                    .strip_prefix("gml_Script_")
                    .unwrap_or(&child_code.name)
                    .to_string(),
            )
        };
        let params = infer_function_params(child_code.arguments as usize, &body);
        Ok(Some(Expr::FunctionExpr {
            name: fn_name,
            params,
            is_constructor: false,
            parent_call: None,
            body,
        }))
    }

    fn try_inline_struct_literal(&self, ctor: &Expr, ctor_args: &[Expr]) -> Result<Option<Expr>> {
        if !ctor_args.is_empty() || self.recursion_depth >= 8 {
            return Ok(None);
        }
        let sym = match ctor {
            Expr::Var(VarRef::Simple { name, .. }) if name.contains("anon_") => name.as_str(),
            _ => return Ok(None),
        };
        let child_id = match self.program.code_id(sym) {
            Some(id) if id != self.code_id => id,
            _ => return Ok(None),
        };
        let mut child_ctx = DecompilerCtx::new_child(
            self.program,
            self.assets,
            child_id,
            self.recursion_depth + 1,
        );
        let body = child_ctx.decompile_root()?;
        let mut fields = Vec::new();
        for stmt in &body {
            match stmt {
                Stmt::Assign {
                    target:
                        VarRef::Simple {
                            scope: Scope::Implicit | Scope::SelfScope,
                            name,
                        },
                    op: AssignOp::Assign,
                    value,
                } => {
                    fields.push((name.clone(), value.clone()));
                }
                Stmt::Exit => {}
                _ => return Ok(None),
            }
        }
        Ok(Some(Expr::StructLiteral { fields }))
    }
}

fn infer_function_params(arg_count: usize, body: &[Stmt]) -> Vec<String> {
    // If body references `argument0..N` directly without named params, leave params empty
    // so GM LTS 2026 allows `argument0` / `argument[i]` / `argument_count` freely!
    // (This natively eliminates the `FixArgumentInNamedParamFunctions` UTMT bug!)
    if arg_count == 0 || body_uses_raw_arguments(body) {
        return Vec::new();
    }
    (0..arg_count).map(|i| format!("arg{i}")).collect()
}

fn body_uses_raw_arguments(stmts: &[Stmt]) -> bool {
    for s in stmts {
        if stmt_uses_raw_arguments(s) {
            return true;
        }
    }
    false
}

fn stmt_uses_raw_arguments(s: &Stmt) -> bool {
    match s {
        Stmt::Assign { target, value, .. } => {
            varref_uses_raw_arguments(target) || expr_uses_raw_arguments(value)
        }
        Stmt::VarDecl { init, .. } => init.as_ref().is_some_and(expr_uses_raw_arguments),
        Stmt::StaticDecl { init, .. } => expr_uses_raw_arguments(init),
        Stmt::Expr(e) | Stmt::Throw(e) | Stmt::Delete(e) => expr_uses_raw_arguments(e),
        Stmt::Return(e) => e.as_ref().is_some_and(expr_uses_raw_arguments),
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            expr_uses_raw_arguments(cond)
                || body_uses_raw_arguments(then_body)
                || body_uses_raw_arguments(else_body)
        }
        Stmt::While { cond, body } | Stmt::DoUntil { body, cond } => {
            expr_uses_raw_arguments(cond) || body_uses_raw_arguments(body)
        }
        Stmt::Repeat { count, body } => {
            expr_uses_raw_arguments(count) || body_uses_raw_arguments(body)
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            init.as_deref().is_some_and(stmt_uses_raw_arguments)
                || cond.as_ref().is_some_and(expr_uses_raw_arguments)
                || step.as_deref().is_some_and(stmt_uses_raw_arguments)
                || body_uses_raw_arguments(body)
        }
        Stmt::Switch { expr, cases } => {
            expr_uses_raw_arguments(expr)
                || cases.iter().any(|c| {
                    c.labels
                        .iter()
                        .any(|l| l.as_ref().is_some_and(expr_uses_raw_arguments))
                        || body_uses_raw_arguments(&c.body)
                })
        }
        Stmt::With { target, body } => {
            expr_uses_raw_arguments(target) || body_uses_raw_arguments(body)
        }
        Stmt::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            body_uses_raw_arguments(try_body)
                || body_uses_raw_arguments(catch_body)
                || body_uses_raw_arguments(finally_body)
        }
        // Do NOT descend into nested FunctionDecl — those have their own argument scope
        Stmt::FunctionDecl { .. }
        | Stmt::Exit
        | Stmt::Break
        | Stmt::Continue
        | Stmt::Comment(_) => false,
    }
}

fn varref_uses_raw_arguments(v: &VarRef) -> bool {
    match v {
        VarRef::Simple { name, .. } => {
            name == "argument"
                || name == "argument_count"
                || name.strip_prefix("argument").is_some_and(|rest| {
                    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                })
        }
        VarRef::Field { target, .. } => expr_uses_raw_arguments(target),
        VarRef::Index {
            target, indices, ..
        } => expr_uses_raw_arguments(target) || indices.iter().any(expr_uses_raw_arguments),
    }
}

fn expr_uses_raw_arguments(e: &Expr) -> bool {
    match e {
        Expr::Var(v) => varref_uses_raw_arguments(v),
        Expr::Unary { expr, .. } => expr_uses_raw_arguments(expr),
        Expr::Binary { left, right, .. } => {
            expr_uses_raw_arguments(left) || expr_uses_raw_arguments(right)
        }
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_uses_raw_arguments(cond)
                || expr_uses_raw_arguments(then_expr)
                || expr_uses_raw_arguments(else_expr)
        }
        Expr::Call { args, .. } => args.iter().any(expr_uses_raw_arguments),
        Expr::CallExpr { callee, args } => {
            expr_uses_raw_arguments(callee) || args.iter().any(expr_uses_raw_arguments)
        }
        Expr::NewObject { ctor, args } => {
            expr_uses_raw_arguments(ctor) || args.iter().any(expr_uses_raw_arguments)
        }
        Expr::ArrayLiteral(items) => items.iter().any(expr_uses_raw_arguments),
        Expr::StructLiteral { fields } => fields.iter().any(|(_, v)| expr_uses_raw_arguments(v)),
        Expr::PreInc(v) | Expr::PreDec(v) | Expr::PostInc(v) | Expr::PostDec(v) => {
            varref_uses_raw_arguments(v)
        }
        Expr::FunctionExpr { .. } => false,
        _ => false,
    }
}

fn negate_expr(expr: Expr) -> Expr {
    match expr {
        Expr::Unary {
            op: UnaryOp::Not,
            expr,
        } => *expr,
        Expr::Binary { op, left, right } => {
            let inv = match op {
                BinOp::Eq => Some(BinOp::Neq),
                BinOp::Neq => Some(BinOp::Eq),
                BinOp::Lt => Some(BinOp::Gte),
                BinOp::Lte => Some(BinOp::Gt),
                BinOp::Gt => Some(BinOp::Lte),
                BinOp::Gte => Some(BinOp::Lt),
                _ => None,
            };
            if let Some(inv_op) = inv {
                Expr::Binary {
                    op: inv_op,
                    left,
                    right,
                }
            } else {
                Expr::Unary {
                    op: UnaryOp::Not,
                    expr: Box::new(Expr::Binary { op, left, right }),
                }
            }
        }
        other => Expr::Unary {
            op: UnaryOp::Not,
            expr: Box::new(other),
        },
    }
}

fn is_noop_expr(expr: &Expr) -> bool {
    matches!(expr, Expr::Undefined)
}

fn has_side_effects(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Call { .. }
            | Expr::CallExpr { .. }
            | Expr::NewObject { .. }
            | Expr::PreInc(_)
            | Expr::PreDec(_)
            | Expr::PostInc(_)
            | Expr::PostDec(_)
    )
}

fn strip_trailing_noop(stmts: Vec<Stmt>) -> Vec<Stmt> {
    stmts
}

/// AST post-processing: compound assignments (`+=`, `++`), `for` loop recovery, `var` declarations.
fn post_process_stmts(mut stmts: Vec<Stmt>, locals: &BTreeSet<String>) -> Vec<Stmt> {
    stmts = stmts.into_iter().map(simplify_stmt).collect();
    stmts = recover_for_loops(stmts);
    // Strip redundant trailing `exit;` at end of script/function
    while matches!(stmts.last(), Some(Stmt::Exit)) {
        stmts.pop();
    }
    // Insert `var` declarations at first assignment (including inside `for` init & nested blocks)
    if !locals.is_empty() {
        let mut declared = BTreeSet::new();
        inline_var_decls_in_block(&mut stmts, locals, &mut declared);
        // Any remaining locals never directly assigned (e.g. array-only) get a `var x;` at the top
        let mut prefix = Vec::new();
        for name in locals {
            if !declared.contains(name) {
                prefix.push(Stmt::VarDecl {
                    name: name.clone(),
                    init: None,
                });
            }
        }
        if !prefix.is_empty() {
            prefix.extend(stmts);
            stmts = prefix;
        }
    }
    stmts
}

fn simplify_stmt(stmt: Stmt) -> Stmt {
    match stmt {
        Stmt::Assign {
            target,
            op: AssignOp::Assign,
            value,
        } => {
            // `x = x + 1` -> `x++`, `x = x - 1` -> `x--`, `x = x + y` -> `x += y`
            if let Expr::Binary { op, left, right } = &value {
                if matches!(left.as_ref(), Expr::Var(v) if v == &target) {
                    if *op == BinOp::Add && matches!(right.as_ref(), Expr::Int(1)) {
                        return Stmt::Expr(Expr::PostInc(Box::new(target)));
                    }
                    if *op == BinOp::Sub && matches!(right.as_ref(), Expr::Int(1)) {
                        return Stmt::Expr(Expr::PostDec(Box::new(target)));
                    }
                    if let Some(assign_op) = op.to_assign_op() {
                        return Stmt::Assign {
                            target,
                            op: assign_op,
                            value: (**right).clone(),
                        };
                    }
                }
            }
            Stmt::Assign {
                target,
                op: AssignOp::Assign,
                value,
            }
        }
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => Stmt::If {
            cond,
            then_body: recover_for_loops(then_body.into_iter().map(simplify_stmt).collect()),
            else_body: recover_for_loops(else_body.into_iter().map(simplify_stmt).collect()),
        },
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => Stmt::For {
            init: init.map(|s| Box::new(simplify_stmt(*s))),
            cond,
            step: step.map(|s| Box::new(simplify_stmt(*s))),
            body: recover_for_loops(body.into_iter().map(simplify_stmt).collect()),
        },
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
            parent_call,
            body: recover_for_loops(body.into_iter().map(simplify_stmt).collect()),
        },
        Stmt::While { cond, body } => Stmt::While {
            cond,
            body: recover_for_loops(body.into_iter().map(simplify_stmt).collect()),
        },
        Stmt::DoUntil { body, cond } => Stmt::DoUntil {
            body: recover_for_loops(body.into_iter().map(simplify_stmt).collect()),
            cond,
        },
        Stmt::Repeat { count, body } => Stmt::Repeat {
            count,
            body: recover_for_loops(body.into_iter().map(simplify_stmt).collect()),
        },
        Stmt::With { target, body } => Stmt::With {
            target,
            body: recover_for_loops(body.into_iter().map(simplify_stmt).collect()),
        },
        Stmt::Switch { expr, cases } => Stmt::Switch {
            expr,
            cases: cases
                .into_iter()
                .map(|c| SwitchCase {
                    labels: c.labels,
                    body: recover_for_loops(c.body.into_iter().map(simplify_stmt).collect()),
                })
                .collect(),
        },
        other => other,
    }
}

fn assigned_simple_var(stmt: &Stmt) -> Option<&str> {
    match stmt {
        Stmt::VarDecl {
            name,
            init: Some(_),
        } => Some(name.as_str()),
        Stmt::Assign {
            target: VarRef::Simple { name, .. },
            ..
        } => Some(name.as_str()),
        Stmt::Expr(Expr::PostInc(v) | Expr::PostDec(v) | Expr::PreInc(v) | Expr::PreDec(v)) => {
            match v.as_ref() {
                VarRef::Simple { name, .. } => Some(name.as_str()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn recover_for_loops(stmts: Vec<Stmt>) -> Vec<Stmt> {
    let mut out: Vec<Stmt> = Vec::with_capacity(stmts.len());
    for stmt in stmts {
        if let Stmt::While { cond, mut body } = stmt {
            let step_var = body.last().and_then(|last| {
                let is_step = matches!(
                    last,
                    Stmt::Expr(
                        Expr::PostInc(_) | Expr::PostDec(_) | Expr::PreInc(_) | Expr::PreDec(_)
                    ) | Stmt::Assign {
                        op: AssignOp::Add | AssignOp::Sub,
                        ..
                    }
                );
                if is_step {
                    assigned_simple_var(last)
                } else {
                    None
                }
            });
            let init_var = out.last().and_then(|prev| {
                let is_init = matches!(
                    prev,
                    Stmt::Assign {
                        op: AssignOp::Assign,
                        ..
                    } | Stmt::VarDecl { init: Some(_), .. }
                );
                if is_init {
                    assigned_simple_var(prev)
                } else {
                    None
                }
            });
            if step_var.is_some() && step_var == init_var {
                let init = out.pop().unwrap();
                let step = body.pop().unwrap();
                out.push(Stmt::For {
                    init: Some(Box::new(init)),
                    cond: Some(cond),
                    step: Some(Box::new(step)),
                    body,
                });
                continue;
            }
            out.push(Stmt::While { cond, body });
        } else {
            out.push(stmt);
        }
    }
    out
}

fn try_inline_var_decl(
    stmt: &mut Stmt,
    locals: &BTreeSet<String>,
    declared: &mut BTreeSet<String>,
) -> bool {
    if let Stmt::Assign {
        target: VarRef::Simple {
            scope: Scope::Local,
            name,
        },
        op: AssignOp::Assign,
        value,
    } = stmt
    {
        if locals.contains(name) && declared.insert(name.clone()) {
            let n = name.clone();
            let v = value.clone();
            *stmt = Stmt::VarDecl {
                name: n,
                init: Some(v),
            };
            return true;
        }
    }
    false
}

fn collect_local_names_in_varref(v: &VarRef, out: &mut BTreeSet<String>) {
    match v {
        VarRef::Simple {
            scope: Scope::Local,
            name,
        } => {
            out.insert(name.clone());
        }
        VarRef::Simple { .. } => {}
        VarRef::Field { target, .. } => collect_local_names_in_expr(target, out),
        VarRef::Index {
            target, indices, ..
        } => {
            collect_local_names_in_expr(target, out);
            for idx in indices {
                collect_local_names_in_expr(idx, out);
            }
        }
    }
}

fn collect_local_names_in_expr(e: &Expr, out: &mut BTreeSet<String>) {
    match e {
        Expr::Var(v) => collect_local_names_in_varref(v, out),
        Expr::Unary { expr, .. } => collect_local_names_in_expr(expr, out),
        Expr::Binary { left, right, .. } => {
            collect_local_names_in_expr(left, out);
            collect_local_names_in_expr(right, out);
        }
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            collect_local_names_in_expr(cond, out);
            collect_local_names_in_expr(then_expr, out);
            collect_local_names_in_expr(else_expr, out);
        }
        Expr::Call { args, .. } => {
            for a in args {
                collect_local_names_in_expr(a, out);
            }
        }
        Expr::CallExpr { callee, args } | Expr::NewObject { ctor: callee, args } => {
            collect_local_names_in_expr(callee, out);
            for a in args {
                collect_local_names_in_expr(a, out);
            }
        }
        Expr::ArrayLiteral(items) => {
            for it in items {
                collect_local_names_in_expr(it, out);
            }
        }
        Expr::StructLiteral { fields } => {
            for (_, v) in fields {
                collect_local_names_in_expr(v, out);
            }
        }
        Expr::PreInc(v) | Expr::PreDec(v) | Expr::PostInc(v) | Expr::PostDec(v) => {
            collect_local_names_in_varref(v, out);
        }
        _ => {}
    }
}

fn collect_local_names_in_stmt(s: &Stmt, out: &mut BTreeSet<String>) {
    match s {
        Stmt::Assign { target, value, .. } => {
            collect_local_names_in_varref(target, out);
            collect_local_names_in_expr(value, out);
        }
        Stmt::VarDecl { name, init } => {
            out.insert(name.clone());
            if let Some(e) = init {
                collect_local_names_in_expr(e, out);
            }
        }
        Stmt::StaticDecl { init, .. } => collect_local_names_in_expr(init, out),
        Stmt::Expr(e) | Stmt::Throw(e) | Stmt::Delete(e) => collect_local_names_in_expr(e, out),
        Stmt::Return(Some(e)) => collect_local_names_in_expr(e, out),
        Stmt::If {
            cond,
            then_body,
            else_body,
        } => {
            collect_local_names_in_expr(cond, out);
            for st in then_body {
                collect_local_names_in_stmt(st, out);
            }
            for st in else_body {
                collect_local_names_in_stmt(st, out);
            }
        }
        Stmt::While { cond, body } | Stmt::DoUntil { body, cond } => {
            collect_local_names_in_expr(cond, out);
            for st in body {
                collect_local_names_in_stmt(st, out);
            }
        }
        Stmt::Repeat { count, body } => {
            collect_local_names_in_expr(count, out);
            for st in body {
                collect_local_names_in_stmt(st, out);
            }
        }
        Stmt::For {
            init,
            cond,
            step,
            body,
        } => {
            if let Some(i) = init {
                collect_local_names_in_stmt(i, out);
            }
            if let Some(c) = cond {
                collect_local_names_in_expr(c, out);
            }
            if let Some(st) = step {
                collect_local_names_in_stmt(st, out);
            }
            for st in body {
                collect_local_names_in_stmt(st, out);
            }
        }
        Stmt::Switch { expr, cases } => {
            collect_local_names_in_expr(expr, out);
            for c in cases {
                for l in &c.labels {
                    if let Some(e) = l {
                        collect_local_names_in_expr(e, out);
                    }
                }
                for st in &c.body {
                    collect_local_names_in_stmt(st, out);
                }
            }
        }
        Stmt::With { target, body } => {
            collect_local_names_in_expr(target, out);
            for st in body {
                collect_local_names_in_stmt(st, out);
            }
        }
        Stmt::TryCatch {
            try_body,
            catch_body,
            finally_body,
            ..
        } => {
            for st in try_body {
                collect_local_names_in_stmt(st, out);
            }
            for st in catch_body {
                collect_local_names_in_stmt(st, out);
            }
            for st in finally_body {
                collect_local_names_in_stmt(st, out);
            }
        }
        _ => {}
    }
}

fn inline_var_decls_in_block(
    stmts: &mut [Stmt],
    locals: &BTreeSet<String>,
    declared: &mut BTreeSet<String>,
) {
    let n = stmts.len();
    for i in 0..n {
        if try_inline_var_decl(&mut stmts[i], locals, declared) {
            continue;
        }
        // Any local referenced in statements AFTER stmts[i] must NOT be declared inside a
        // nested block of stmts[i] (avoids Feather GM2043 out-of-scope local warnings).
        let mut used_after = BTreeSet::new();
        for later in &stmts[i + 1..] {
            collect_local_names_in_stmt(later, &mut used_after);
        }
        let allowed_nested: BTreeSet<String> = locals
            .iter()
            .filter(|name| !used_after.contains(*name))
            .cloned()
            .collect();

        match &mut stmts[i] {
            Stmt::For { init, body, .. } => {
                if let Some(init_s) = init {
                    try_inline_var_decl(init_s, &allowed_nested, declared);
                }
                inline_var_decls_in_block(body, &allowed_nested, declared);
            }
            Stmt::If {
                then_body,
                else_body,
                ..
            } => {
                let mut used_in_else = BTreeSet::new();
                for s in else_body.iter() {
                    collect_local_names_in_stmt(s, &mut used_in_else);
                }
                let mut used_in_then = BTreeSet::new();
                for s in then_body.iter() {
                    collect_local_names_in_stmt(s, &mut used_in_then);
                }
                let allowed_then: BTreeSet<String> = allowed_nested
                    .iter()
                    .filter(|n| !used_in_else.contains(*n))
                    .cloned()
                    .collect();
                let allowed_else: BTreeSet<String> = allowed_nested
                    .iter()
                    .filter(|n| !used_in_then.contains(*n))
                    .cloned()
                    .collect();
                inline_var_decls_in_block(then_body, &allowed_then, declared);
                inline_var_decls_in_block(else_body, &allowed_else, declared);
            }
            Stmt::While { body, cond } | Stmt::DoUntil { body, cond } => {
                let mut used_in_cond = BTreeSet::new();
                collect_local_names_in_expr(cond, &mut used_in_cond);
                let allowed_body: BTreeSet<String> = allowed_nested
                    .iter()
                    .filter(|n| !used_in_cond.contains(*n))
                    .cloned()
                    .collect();
                inline_var_decls_in_block(body, &allowed_body, declared);
            }
            Stmt::Repeat { body, .. } | Stmt::With { body, .. } => {
                inline_var_decls_in_block(body, &allowed_nested, declared);
            }
            Stmt::Switch { cases, .. } => {
                // In switch statements, locals used across multiple cases should stay hoisted
                let mut case_uses: Vec<BTreeSet<String>> = Vec::with_capacity(cases.len());
                for c in cases.iter() {
                    let mut u = BTreeSet::new();
                    for s in &c.body {
                        collect_local_names_in_stmt(s, &mut u);
                    }
                    case_uses.push(u);
                }
                for (ci, c) in cases.iter_mut().enumerate() {
                    let allowed_case: BTreeSet<String> = allowed_nested
                        .iter()
                        .filter(|n| {
                            !case_uses
                                .iter()
                                .enumerate()
                                .any(|(oj, u)| oj != ci && u.contains(*n))
                        })
                        .cloned()
                        .collect();
                    inline_var_decls_in_block(&mut c.body, &allowed_case, declared);
                }
            }
            _ => {}
        }
    }
}
