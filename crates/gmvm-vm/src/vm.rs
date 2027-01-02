use crate::bytecode::{Instruction, Opcode, Type};
use crate::game::World;
use crate::program::{ArgKind, CallTarget, InstField, Program, instruction_scope};
use crate::value::{Array, Callable, FxHashMap, FxHashSet, Method, Struct, StructData, Variables};
use crate::{Error, Result, Value};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

pub use gmvm_core::INSTANCE_BASE;
pub(crate) const ARRAY_LIMIT: usize = 1 << 20;
const FRAME_STACK_LIMIT: usize = 65_536;
const CALL_LIMIT: usize = 128;

#[derive(Clone, Debug, Default)]
pub(crate) enum Receiver {
    #[default]
    Global,
    Instance(i32),
    Struct(Struct),
}

impl Receiver {
    #[inline]
    pub(crate) fn value(&self) -> Value {
        match self {
            Self::Global => Value::Int(-5),
            Self::Instance(id) => Value::Int(*id),
            Self::Struct(data) => Value::Struct(data.clone()),
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Context {
    pub this: Receiver,
    pub other: Receiver,
    pub event: Option<(usize, u32, u32)>,
}

impl Context {
    #[inline]
    pub(crate) fn instance(id: i32) -> Self {
        Self {
            this: Receiver::Instance(id),
            other: Receiver::Instance(id),
            event: None,
        }
    }
}

pub(crate) struct Slot {
    value: Value,
    ty: Type,
}

struct Environment {
    original: Context,
    remaining: std::vec::IntoIter<Receiver>,
}

#[derive(Clone, Debug)]
pub(crate) struct TimeSource {
    pub parent: i32,
    pub period: f64,
    pub units: i32, // 0 = seconds, 1 = frames
    pub callback: Value,
    pub args: Vec<Value>,
    pub reps_remaining: i32, // -1 = infinite
    pub remaining: f64,
    pub state: i32, // 0 = initial, 1 = active, 2 = paused, 3 = stopped
}

#[derive(Default)]
pub(crate) struct FileFindState {
    pub results: Vec<String>,
    pub index: usize,
}

#[derive(Clone, Debug)]
struct TryHook {
    catch_pc: Option<usize>,
    finally_pc: Option<usize>,
    stack_depth: usize,
}

struct Frame {
    code: usize,
    stack_base: usize,
    locals_base: usize,
    fast_locals: usize,
    arg_base: usize,
    arg_len: usize,
    args_array: Option<Array>,
    overflow_locals: Option<Variables>,
    context: Context,
    scopes: Vec<Environment>,
    saved_arrays: Vec<Value>,
    try_hooks: Vec<TryHook>,
}

impl Frame {
    #[inline]
    fn materialize_args(&mut self, arg_stack: &[Value]) -> Array {
        if let Some(arr) = &self.args_array {
            return arr.clone();
        }
        let arr = Rc::new(RefCell::new(
            arg_stack[self.arg_base..self.arg_base + self.arg_len].to_vec(),
        ));
        self.args_array = Some(arr.clone());
        arr
    }
}

pub struct Vm {
    pub program: Program,
    pub globals: Variables,
    pub trace: bool,
    pub instruction_limit: u64,
    pub total_instructions: u64,
    pub debug_log: Vec<String>,
    pub strict_builtins: bool,
    pub(crate) warned_unknown_builtins: FxHashSet<Arc<str>>,
    pub(crate) world: World,
    pub(crate) epsilon: f64,
    pub(crate) rng: crate::builtins::Random,
    pub(crate) data: crate::builtins::DataStructures,
    pub(crate) ini: Option<crate::ini::Ini>,
    pub(crate) files: crate::text_files::TextFiles,
    pub(crate) buffers: crate::buffers::Buffers,
    pub(crate) statics: FxHashMap<usize, Struct>,
    static_initialized: FxHashSet<usize>,
    pending_array_owner: Option<i64>,
    pub(crate) time_sources: FxHashMap<i32, TimeSource>,
    pub(crate) next_time_source: i32,
    pub(crate) file_find: FileFindState,
    pub(crate) clipboard: String,
    pub(crate) thrown: Option<Value>,
    op_stack: Vec<Slot>,
    locals_stack: Vec<Value>,
    arg_stack: Vec<Value>,
    vec_pool: Vec<Vec<Value>>,
    remaining: u64,
    pub(crate) execution_depth: usize,
}

impl Vm {
    pub fn new(program: Program) -> Self {
        Self {
            program,
            globals: FxHashMap::default(),
            trace: false,
            instruction_limit: 50_000_000,
            total_instructions: 0,
            debug_log: Vec::new(),
            strict_builtins: std::env::var("GMVM_STRICT_BUILTINS")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            warned_unknown_builtins: FxHashSet::default(),
            world: World::default(),
            epsilon: 0.000_01,
            rng: Default::default(),
            data: Default::default(),
            ini: None,
            files: Default::default(),
            buffers: Default::default(),
            statics: FxHashMap::default(),
            static_initialized: FxHashSet::default(),
            pending_array_owner: None,
            time_sources: FxHashMap::default(),
            next_time_source: 1,
            file_find: FileFindState::default(),
            clipboard: String::new(),
            thrown: None,
            op_stack: Vec::with_capacity(256),
            locals_stack: Vec::with_capacity(256),
            arg_stack: Vec::with_capacity(64),
            vec_pool: Vec::with_capacity(16),
            remaining: 0,
            execution_depth: 0,
        }
    }

    pub fn set_strict_builtins(&mut self, strict: bool) {
        self.strict_builtins = strict;
    }

    pub fn unknown_builtins_called(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .warned_unknown_builtins
            .iter()
            .map(|s| s.to_string())
            .collect();
        names.sort();
        names
    }

    pub fn execute(&mut self, code: usize, arguments: Vec<Value>) -> Result<Value> {
        self.reset_budget();
        self.run_code(code, Context::default(), arguments, 0)
    }

    pub fn execute_named(&mut self, name: &str, arguments: Vec<Value>) -> Result<Value> {
        let id = self
            .program
            .code_id(name)
            .ok_or_else(|| Error::new(format!("unknown code {name}")))?;
        self.execute(id, arguments)
    }

    pub fn run_initializers(&mut self) -> Result<()> {
        self.reset_budget();
        self.program
            .initializers
            .clone()
            .into_iter()
            .try_for_each(|code| {
                self.run_code(code, Context::default(), Vec::new(), 0)
                    .map(|_| ())
            })
    }

    pub(crate) fn reset_budget(&mut self) {
        self.remaining = self.instruction_limit;
    }

    #[inline(always)]
    pub(crate) fn return_default(&self) -> Value {
        if self.program.info.legacy_scripts() {
            Value::Int(0)
        } else {
            Value::Undefined
        }
    }

    pub(crate) fn get_or_create_static(&mut self, code: usize) -> Struct {
        self.statics
            .entry(code)
            .or_insert_with(|| {
                let cname = self.program.codes.get(code).map(|c| {
                    let s = c.name.as_ref();
                    let short = s
                        .strip_prefix("gml_Script_")
                        .or_else(|| s.strip_prefix("gml_GlobalScript_"))
                        .unwrap_or(s);
                    Arc::from(short)
                });
                Rc::new(RefCell::new(StructData {
                    fields: FxHashMap::default(),
                    proto: None,
                    constructor: cname,
                }))
            })
            .clone()
    }

    pub(crate) fn process_time_sources(&mut self) -> Result<()> {
        if self.time_sources.is_empty() {
            return Ok(());
        }
        let fps = self.world.fps.max(1.0);
        let dt_sec = 1.0 / fps;
        let ids: Vec<i32> = self.time_sources.keys().copied().collect();
        let mut to_fire: Vec<(Value, Vec<Value>)> = Vec::new();
        for id in ids {
            let Some(ts) = self.time_sources.get_mut(&id) else {
                continue;
            };
            if ts.state != 1 {
                continue;
            }
            ts.remaining -= if ts.units == 1 { 1.0 } else { dt_sec };
            if ts.remaining <= 0.0 {
                to_fire.push((ts.callback.clone(), ts.args.clone()));
                if ts.reps_remaining > 0 {
                    ts.reps_remaining -= 1;
                    if ts.reps_remaining == 0 {
                        ts.state = 3;
                    } else {
                        ts.remaining = ts.period.max(0.0);
                    }
                } else {
                    ts.remaining = ts.period.max(0.0);
                }
            }
        }
        for (callback, args) in to_fire {
            if self.world.ended || self.world.restart_requested || self.world.next_room.is_some() {
                break;
            }
            let ctx = Context::default();
            self.call_value(callback, Value::Undefined, &ctx, args, 0)?;
        }
        Ok(())
    }

    pub(crate) fn run_code(
        &mut self,
        code: usize,
        context: Context,
        arguments: Vec<Value>,
        depth: usize,
    ) -> Result<Value> {
        self.execution_depth += 1;
        let result = self.run_body(code, context, arguments, depth);
        self.execution_depth -= 1;
        if self.execution_depth == 0 {
            self.world.remove_destroyed();
        }
        result
    }

    #[inline(always)]
    fn pop_slot(&mut self, base: usize, ty: Type) -> Result<Value> {
        if self.op_stack.len() <= base {
            return Err(Error::new("operand stack underflow"));
        }
        let slot = self.op_stack.pop().unwrap();
        if slot.ty.width() != ty.width() {
            return Err(Error::new(format!(
                "stack type mismatch ({:?} as {ty:?})",
                slot.ty
            )));
        }
        Ok(slot.value)
    }

    #[inline(always)]
    fn take_slot(&mut self, base: usize) -> Result<Slot> {
        if self.op_stack.len() <= base {
            return Err(Error::new("operand stack underflow"));
        }
        Ok(self.op_stack.pop().unwrap())
    }

    #[inline(always)]
    fn push_slot(&mut self, value: Value, ty: Type) {
        self.op_stack.push(Slot { value, ty });
    }

    #[inline(always)]
    fn peek_slot(&self, base: usize) -> Result<&Value> {
        if self.op_stack.len() <= base {
            return Err(Error::new("operand stack underflow"));
        }
        Ok(&self.op_stack.last().unwrap().value)
    }

    #[inline]
    fn pop_arguments(&mut self, base: usize, count: usize) -> Result<Vec<Value>> {
        if count == 0 {
            return Ok(Vec::new());
        }
        if self.op_stack.len() - base < count {
            return Err(Error::new("not enough operands for call"));
        }
        let mut args = self.vec_pool.pop().unwrap_or_default();
        args.clear();
        args.reserve(count);
        for _ in 0..count {
            args.push(self.pop_slot(base, Type::Variable)?);
        }
        Ok(args)
    }

    #[inline]
    fn recycle_vec(&mut self, mut vec: Vec<Value>) {
        if self.vec_pool.len() < 32 && vec.capacity() > 0 && vec.capacity() <= 64 {
            vec.clear();
            self.vec_pool.push(vec);
        }
    }

    #[inline]
    fn stack_boundary(&self, base: usize, end: usize, mut bytes: usize) -> Result<usize> {
        let mut index = end;
        while bytes != 0 {
            if index <= base {
                return Err(Error::new("operand stack underflow"));
            }
            index -= 1;
            bytes = bytes
                .checked_sub(self.op_stack[index].ty.width())
                .ok_or_else(|| Error::new("stack operation splits a value"))?;
        }
        Ok(index)
    }

    fn duplicate_slots(&mut self, base: usize, instruction: Instruction) -> Result<()> {
        let size = instruction.first.width();
        let end = self.op_stack.len();
        let top_count = usize::from(instruction.extra);
        let below_count = usize::from(instruction.comparison & 0x7f) >> 3;
        if below_count != 0 {
            if top_count != 0 {
                let middle = self.stack_boundary(base, end, top_count * size)?;
                let start = self.stack_boundary(base, middle, below_count * size)?;
                self.op_stack[start..end].rotate_left(middle - start);
            }
        } else {
            let start = self.stack_boundary(base, end, (top_count + 1) * size)?;
            for index in start..end {
                let val = self.op_stack[index].value.clone();
                let ty = self.op_stack[index].ty;
                self.op_stack.push(Slot { value: val, ty });
            }
        }
        Ok(())
    }

    #[inline]
    fn pop_receiver_operand(&mut self, base: usize) -> Result<Value> {
        let value = self.pop_slot(base, Type::Int)?;
        if value.id() == -9 {
            self.pop_slot(base, Type::Variable)
        } else {
            Ok(value)
        }
    }

    fn run_body(
        &mut self,
        code: usize,
        context: Context,
        mut arguments: Vec<Value>,
        depth: usize,
    ) -> Result<Value> {
        if depth >= CALL_LIMIT {
            return Err(Error::new("GML call depth limit exceeded"));
        }
        let (body, mut pc, fast_locals) = {
            let entry = self
                .program
                .codes
                .get(code)
                .ok_or_else(|| Error::new(format!("unknown code #{code}")))?;
            (entry.body, entry.entry, usize::from(entry.fast_locals))
        };
        let stack_base = self.op_stack.len();
        let locals_base = self.locals_stack.len();
        if fast_locals > 0 {
            self.locals_stack
                .resize(locals_base + fast_locals, Value::Undefined);
        }
        let arg_base = self.arg_stack.len();
        let arg_len = arguments.len();
        if arg_len > 0 {
            self.arg_stack.extend(arguments.drain(..));
        }
        self.recycle_vec(arguments);

        let mut frame = Frame {
            code,
            stack_base,
            locals_base,
            fast_locals,
            arg_base,
            arg_len,
            args_array: None,
            overflow_locals: None,
            context,
            scopes: Vec::new(),
            saved_arrays: Vec::new(),
            try_hooks: Vec::new(),
        };

        let outcome = self.execute_loop(&mut frame, body, &mut pc, depth);

        self.op_stack.truncate(stack_base);
        self.locals_stack.truncate(locals_base);
        self.arg_stack.truncate(arg_base);
        outcome
    }

    fn execute_loop(
        &mut self,
        frame: &mut Frame,
        body: usize,
        pc: &mut usize,
        depth: usize,
    ) -> Result<Value> {
        let base = frame.stack_base;
        while let Some(&instruction) = self.program.bodies[body].instructions.get(*pc) {
            if self.remaining == 0 {
                let name = &self.program.codes[frame.code].name;
                return Err(Error::new(format!(
                    "{name}: instruction budget exceeded at {:#x}",
                    instruction.address
                )));
            }
            if self.op_stack.len() - base > FRAME_STACK_LIMIT {
                let name = &self.program.codes[frame.code].name;
                return Err(Error::new(format!("{name}: operand stack limit exceeded")));
            }
            self.remaining -= 1;
            self.total_instructions += 1;
            if self.trace {
                let name = &self.program.codes[frame.code].name;
                eprintln!(
                    "{name} {:#010x} {:?} {:?}/{:?} {} stack={}",
                    instruction.address,
                    instruction.opcode,
                    instruction.first,
                    instruction.second,
                    self.program.symbol_name(&instruction).unwrap_or(""),
                    self.op_stack.len() - base
                );
            }
            *pc += 1;
            match self.interpret(frame, instruction, pc, depth) {
                Ok(Some(value)) => return Ok(value),
                Ok(None) => {}
                Err(error) => {
                    if let Some(hook) = frame.try_hooks.pop() {
                        self.op_stack.truncate(hook.stack_depth);
                        let err_val = self
                            .thrown
                            .take()
                            .unwrap_or_else(|| Value::Text(Arc::from(error.to_string())));
                        if let Some(catch_pc) = hook.catch_pc {
                            self.push_slot(err_val, Type::Variable);
                            *pc = catch_pc;
                            continue;
                        } else if let Some(finally_pc) = hook.finally_pc {
                            *pc = finally_pc;
                            continue;
                        }
                    }
                    let name = &self.program.codes[frame.code].name;
                    return Err(error.context(&format!(
                        "{name} @ {:#x} {:?}",
                        instruction.address, instruction.opcode
                    )));
                }
            }
            if self.world.ended {
                break;
            }
        }
        Ok(self.return_default())
    }

    #[inline(always)]
    fn interpret(
        &mut self,
        frame: &mut Frame,
        instruction: Instruction,
        pc: &mut usize,
        depth: usize,
    ) -> Result<Option<Value>> {
        use Opcode::*;
        let a = instruction.first;
        let b = instruction.second;
        let base = frame.stack_base;
        match instruction.opcode {
            PushShort => {
                self.push_slot(Value::Int(i32::from(instruction.immediate)), Type::Short);
            }
            PushLocal => {
                let slot = instruction.local_slot;
                let value = if slot != u16::MAX && instruction.variable_access() == 0xa0 {
                    self.locals_stack[frame.locals_base + usize::from(slot)].clone()
                } else {
                    self.load_variable(frame, instruction)?
                };
                self.push_slot(value, a);
            }
            Push | PushGlobal | PushBuiltin => {
                let value = if instruction.variable() {
                    self.load_variable(frame, instruction)?
                } else {
                    self.literal(instruction)?
                };
                self.push_slot(value, a);
            }
            Store => {
                let slot = instruction.local_slot;
                if slot != u16::MAX
                    && instruction.first != Type::Short
                    && instruction.variable_access() == 0xa0
                {
                    let value = self.pop_slot(base, instruction.second)?;
                    self.locals_stack[frame.locals_base + usize::from(slot)] = value;
                } else {
                    self.store_variable(frame, instruction)?;
                }
            }
            Conv => {
                let value = self.pop_slot(base, a)?;
                self.push_slot(convert(value, b)?, b);
            }
            Dup => self.duplicate_slots(base, instruction)?,
            Discard => {
                self.pop_slot(base, a)?;
            }
            Exit => return Ok(Some(self.return_default())),
            Return => return self.pop_slot(base, a).map(Some),
            Branch => {
                *pc = target(instruction)?;
            }
            BranchTrue => {
                if self.pop_slot(base, Type::Bool)?.truth() {
                    *pc = target(instruction)?;
                }
            }
            BranchFalse => {
                if !self.pop_slot(base, Type::Bool)?.truth() {
                    *pc = target(instruction)?;
                }
            }
            WithEnter => {
                let selector = self.pop_receiver_operand(base)?;
                let mut receivers = self.select(&selector, &frame.context).into_iter();
                let original = frame.context.clone();
                if let Some(this) = receivers.next() {
                    frame.context.other = original.this.clone();
                    frame.context.this = this;
                } else {
                    *pc = target(instruction)?;
                }
                frame.scopes.push(Environment {
                    original,
                    remaining: receivers,
                });
            }
            WithNext => {
                let environment = frame
                    .scopes
                    .last_mut()
                    .ok_or_else(|| Error::new("popenv without pushenv"))?;
                let next = if instruction.target.is_some() {
                    environment.remaining.find(|receiver| match receiver {
                        Receiver::Instance(id) => {
                            !self.world.pending_destroy.contains(id)
                                && !self.world.deactivated.contains(id)
                                && self.world.instances.contains_key(id)
                        }
                        _ => true,
                    })
                } else {
                    None
                };
                if let Some(this) = next {
                    frame.context.this = this;
                    *pc = target(instruction)?;
                } else {
                    frame.context = frame.scopes.pop().unwrap().original;
                }
            }
            Call => {
                let sym_id = instruction
                    .symbol
                    .ok_or_else(|| Error::new("missing call symbol"))?;
                let argc = instruction.immediate as u16 as usize;
                let arguments = self.pop_arguments(base, argc)?;
                let target = self.program.symbols[sym_id].call_target;
                let value = match target {
                    CallTarget::Code(code_id) => {
                        self.run_code(code_id, frame.context.clone(), arguments, depth + 1)?
                    }
                    CallTarget::Builtin => {
                        let name = self.program.symbols[sym_id].name.as_ref();
                        match name {
                            "@@try_hook@@" => {
                                let catch_pc = arguments.first().and_then(|v| {
                                    let id = v.id();
                                    (id >= 0).then_some(id as usize)
                                });
                                let finally_pc = arguments.get(1).and_then(|v| {
                                    let id = v.id();
                                    (id >= 0).then_some(id as usize)
                                });
                                frame.try_hooks.push(TryHook {
                                    catch_pc,
                                    finally_pc,
                                    stack_depth: self.op_stack.len(),
                                });
                                self.recycle_vec(arguments);
                                Value::Undefined
                            }
                            "@@try_unhook@@" | "@@finish_catch@@" => {
                                if name == "@@try_unhook@@" {
                                    frame.try_hooks.pop();
                                }
                                self.recycle_vec(arguments);
                                Value::Undefined
                            }
                            "@@CopyStatic@@" => {
                                if let Some(parent_val) = arguments.first() {
                                    let parent_code = match parent_val {
                                        Value::Function(c) => Some(*c),
                                        Value::Method(m) => match m.target {
                                            Callable::Code(c) => Some(c),
                                            Callable::Builtin(_) => None,
                                        },
                                        other => self.script_code(other.id()).ok(),
                                    };
                                    if let Some(parent_code) = parent_code {
                                        let parent_static = self.get_or_create_static(parent_code);
                                        let child_static = self.get_or_create_static(frame.code);
                                        if !Rc::ptr_eq(&parent_static, &child_static) {
                                            child_static.borrow_mut().proto = Some(parent_static);
                                        }
                                    }
                                }
                                self.recycle_vec(arguments);
                                Value::Undefined
                            }
                            _ => {
                                let name = self.program.symbols[sym_id].name.clone();
                                let res =
                                    self.call_builtin(&name, &frame.context, arguments, depth + 1)?;
                                res
                            }
                        }
                    }
                };
                self.push_slot(value, Type::Variable);
            }
            CallValue => {
                let function = self.pop_slot(base, Type::Variable)?;
                let receiver = self.pop_slot(base, Type::Variable)?;
                let arguments = self.pop_arguments(base, usize::from(instruction.extra))?;
                let value =
                    self.call_value(function, receiver, &frame.context, arguments, depth + 1)?;
                self.push_slot(value, Type::Variable);
            }
            Extended => self.extended(frame, instruction)?,
            Compare => {
                let right = self.pop_slot(base, a)?;
                let left = self.pop_slot(base, b)?;
                let value = if matches!(instruction.comparison, 3 | 4)
                    && self.is_destroyed_instance_vs_noone(&left, &right)
                {
                    instruction.comparison == 3
                } else {
                    compare(instruction.comparison, &left, &right, self.epsilon)?
                };
                self.push_slot(Value::Bool(value), Type::Bool);
            }
            Neg | Not => {
                let value = self.pop_slot(base, a)?;
                let value = match (instruction.opcode, a, &value) {
                    (Not, Type::Bool, _) => Value::Bool(!value.truth()),
                    (Not, Type::Long, _) => Value::Long(!value.integer()),
                    (Not, Type::Variable, Value::Bool(value)) => Value::Bool(!*value),
                    (Not, Type::Variable, _) => Value::Long(!value.integer()),
                    (Not, _, _) => Value::Int(!value.id()),
                    (Neg, Type::Long, _) | (Neg, Type::Variable, Value::Long(_)) => {
                        Value::Long(value.integer().wrapping_neg())
                    }
                    (Neg, Type::Int | Type::Short, _) | (Neg, Type::Variable, Value::Int(_)) => {
                        Value::Int(value.id().wrapping_neg())
                    }
                    _ => Value::Real(-value.real()),
                };
                self.push_slot(value, a);
            }
            op => {
                let right = self.pop_slot(base, a)?;
                let left = self.pop_slot(base, b)?;
                let ty = promoted(a, b);
                self.push_slot(binary(op, &left, &right, ty)?, ty);
            }
        }
        Ok(None)
    }

    #[inline(always)]
    pub(crate) fn is_destroyed_instance_vs_noone(&self, left: &Value, right: &Value) -> bool {
        let candidate = if is_noone_value(right) {
            instance_id_candidate(left)
        } else if is_noone_value(left) {
            instance_id_candidate(right)
        } else {
            None
        };
        candidate.is_some_and(|id| self.world.is_destroyed_instance(id))
    }

    #[inline]
    fn literal(&self, instruction: Instruction) -> Result<Value> {
        if let Some(sym_id) = instruction.symbol {
            let sym = &self.program.symbols[sym_id];
            return Ok(match sym.call_target {
                CallTarget::Code(code) => Value::Function(code),
                CallTarget::Builtin => Value::Builtin(sym.name.clone()),
            });
        }
        let data = instruction.operand;
        Ok(match instruction.first {
            Type::Short => Value::Int(i32::from(instruction.immediate)),
            Type::Int | Type::Instance => Value::Int(data as i32),
            Type::Long => Value::Long(data as i64),
            Type::Unsigned => Value::Long(data as i64),
            Type::Float => Value::Real(f64::from(f32::from_bits(data as u32))),
            Type::Real => Value::Real(f64::from_bits(data)),
            Type::Bool => Value::Bool(instruction.immediate != 0),
            Type::String => Value::Text(
                self.program
                    .strings
                    .get(data as usize)
                    .cloned()
                    .ok_or_else(|| Error::new(format!("invalid string index {data}")))?,
            ),
            ty => return Err(Error::new(format!("invalid literal type {ty:?}"))),
        })
    }

    pub(crate) fn call_value(
        &mut self,
        value: Value,
        receiver: Value,
        context: &Context,
        args: Vec<Value>,
        depth: usize,
    ) -> Result<Value> {
        let (target, receiver, is_bound_method) = match value {
            Value::Function(code) => (Callable::Code(code), receiver, false),
            Value::Builtin(name) => (Callable::Builtin(name), receiver, false),
            Value::Method(method) => {
                if matches!(method.receiver, Value::Undefined) {
                    (method.target.clone(), receiver, false)
                } else {
                    (method.target.clone(), method.receiver.clone(), true)
                }
            }
            Value::Int(_) | Value::Long(_) | Value::Real(_) | Value::Asset(_) => (
                Callable::Code(self.script_code(value.id())?),
                receiver,
                false,
            ),
            _ => return Err(Error::new(format!("{value} is not callable"))),
        };
        let mut call = context.clone();
        if !matches!(
            receiver,
            Value::Undefined | Value::Function(_) | Value::Method(_) | Value::Builtin(_)
        ) {
            call.this = match self.resolve_receiver(&receiver, context) {
                Ok(resolved) => resolved,
                Err(err) => {
                    if is_bound_method
                        && !matches!(receiver, Value::Struct(_))
                        && receiver.is_number()
                    {
                        if let Some(detached) = self.world.detached_instances.get(&receiver.id()) {
                            Receiver::Struct(detached.clone())
                        } else {
                            return Err(err);
                        }
                    } else {
                        return Err(err);
                    }
                }
            };
        }
        call.other = context.this.clone();
        match target {
            Callable::Code(code) => self.run_code(code, call, args, depth),
            Callable::Builtin(name) => self.call_builtin(&name, &call, args, depth),
        }
    }

    pub(crate) fn bind_method(
        &mut self,
        value: &Value,
        receiver: Value,
        context: &Context,
    ) -> Result<Value> {
        let target = match value {
            Value::Function(code) => Callable::Code(*code),
            Value::Builtin(name) => Callable::Builtin(name.clone()),
            Value::Method(method) => method.target.clone(),
            value => Callable::Code(self.script_code(value.id())?),
        };
        let receiver = if receiver.is_number() && receiver.id() == -1 {
            context.this.value()
        } else if receiver.is_number() && receiver.id() == -2 {
            context.other.value()
        } else if receiver.is_number() && receiver.id() == -16 {
            // Static prototype method in a GMS2.3 constructor binds dynamically to
            // the calling struct/instance receiver.
            Value::Undefined
        } else {
            receiver
        };
        if !matches!(receiver, Value::Struct(_)) && receiver.is_number() {
            let id = receiver.id();
            if id >= INSTANCE_BASE && self.world.instances.contains_key(&id) {
                self.world.method_bound_instances.insert(id);
            }
        }
        Ok(Value::Method(Rc::new(Method { target, receiver })))
    }

    pub(crate) fn valid_script_callback(&self, value: Value) -> Option<Value> {
        match &value {
            Value::Function(_) | Value::Method(_) | Value::Builtin(_) => Some(value),
            Value::Int(_) | Value::Long(_) | Value::Real(_) | Value::Asset(_) => {
                let id = value.id();
                (id >= 0 && self.script_code(id).is_ok()).then_some(value)
            }
            _ => None,
        }
    }

    pub(crate) fn script_code(&self, id: i32) -> Result<usize> {
        let index = if self.program.info.legacy_scripts() {
            id
        } else {
            id.saturating_sub(10_000)
        };
        usize::try_from(index)
            .ok()
            .and_then(|index| self.program.scripts.get(index).copied().flatten())
            .ok_or_else(|| Error::new(format!("unknown script id {id}")))
    }

    pub(crate) fn select(&self, selector: &Value, context: &Context) -> Vec<Receiver> {
        if let Value::Struct(map) = selector {
            return vec![Receiver::Struct(map.clone())];
        }
        match selector.selector_id() {
            Some(-1) => vec![context.this.clone()],
            Some(-2) => vec![context.other.clone()],
            Some(-5) => vec![Receiver::Global],
            Some(id) => self
                .world
                .select(id)
                .into_iter()
                .rev()
                .map(Receiver::Instance)
                .collect(),
            None => Vec::new(),
        }
    }

    #[inline]
    fn is_object_selector(value: &Value) -> bool {
        value
            .selector_id()
            .is_some_and(|id| (0..INSTANCE_BASE).contains(&id))
    }

    #[inline]
    pub(crate) fn resolve_receiver(&self, value: &Value, context: &Context) -> Result<Receiver> {
        if let Value::Struct(map) = value {
            return Ok(Receiver::Struct(map.clone()));
        }
        match value.selector_id() {
            Some(-1 | -6) => Ok(context.this.clone()),
            Some(-2) => Ok(context.other.clone()),
            Some(-5) => Ok(Receiver::Global),
            Some(id) if id >= INSTANCE_BASE && self.world.instances.contains_key(&id) => {
                Ok(Receiver::Instance(id))
            }
            Some(id) if id >= 0 => self
                .world
                .first(id)
                .map(Receiver::Instance)
                .ok_or_else(|| Error::new(format!("no instance for selector {id}"))),
            Some(id) => Err(Error::new(format!("invalid instance selector {id}"))),
            None => Err(Error::new("invalid instance selector")),
        }
    }

    pub(crate) fn get_member(&self, receiver: &Receiver, name: &str) -> Option<Value> {
        match receiver {
            Receiver::Global => self.globals.get(name).cloned(),
            Receiver::Struct(fields) => fields.borrow().get_inherited(name),
            Receiver::Instance(id) => self.world.get_instance_var(*id, name),
        }
    }

    pub(crate) fn set_member(
        &mut self,
        receiver: &Receiver,
        name: Arc<str>,
        value: Value,
    ) -> Result<()> {
        match receiver {
            Receiver::Global => {
                self.globals.insert(name, value);
            }
            Receiver::Struct(fields) => {
                fields.borrow_mut().insert(name, value);
            }
            Receiver::Instance(id) => self.world.set_instance_var(*id, name, value)?,
        }
        Ok(())
    }

    #[inline]
    fn variable_location(
        &mut self,
        base: usize,
        instruction: Instruction,
        scope: i32,
    ) -> Result<(Value, Option<usize>)> {
        let value = match instruction.variable_access() {
            0x00 | 0x10 | 0x90 => {
                let index = array_index(self.pop_slot(base, Type::Int)?.integer())?;
                let mut selector = self.pop_receiver_operand(base)?;
                if selector.id() == -1 && matches!(scope, -5 | -7 | -15 | -16) {
                    selector = Value::Int(scope);
                }
                return Ok((selector, Some(index)));
            }
            0x80 => self.pop_receiver_operand(base)?,
            0xa0 | 0xe0 if scope == -9 => self.pop_slot(base, Type::Variable)?,
            0xa0 | 0xe0 => Value::Int(scope),
            mode => return Err(Error::new(format!("unknown variable access {mode:#x}"))),
        };
        Ok((value, None))
    }

    #[inline]
    fn read_arg_kind(&mut self, frame: &mut Frame, kind: ArgKind) -> Option<Value> {
        match kind {
            ArgKind::None => None,
            ArgKind::Array => Some(Value::Array(frame.materialize_args(&self.arg_stack))),
            ArgKind::Count => {
                let len = match &frame.args_array {
                    Some(arr) => arr.borrow().len(),
                    None => frame.arg_len,
                };
                Some(Value::Int(len as i32))
            }
            ArgKind::Index(idx) => {
                let idx = usize::from(idx);
                if let Some(arr) = &frame.args_array {
                    Some(arr.borrow().get(idx).cloned().unwrap_or_default())
                } else if idx < frame.arg_len {
                    Some(self.arg_stack[frame.arg_base + idx].clone())
                } else {
                    Some(Value::Undefined)
                }
            }
        }
    }

    fn load_variable(&mut self, frame: &mut Frame, instruction: Instruction) -> Result<Value> {
        let sym_id = instruction
            .symbol
            .ok_or_else(|| Error::new("missing symbol"))?;
        let (scope, arg_kind, inst_field, builtin_var) = {
            let sym = &self.program.symbols[sym_id];
            (
                instruction_scope(instruction, sym),
                sym.arg_kind,
                sym.inst_field,
                sym.builtin_var,
            )
        };
        let (selector, index) = self.variable_location(frame.stack_base, instruction, scope)?;

        // Fast path for alarm reads on an instance:
        // indexed `alarm[i]` reads slot `i`, while unindexed `alarm` reads slot `0`
        // (matching GMS2 `Object_GetAlarm` with ARRAY_INDEX_NO_INDEX, e.g. Ch4
        // `obj_incense_bullet` `if (alarm < 0) { alarm[0] = 1; }`).
        if inst_field == Some(InstField::Alarm) {
            if let Ok(Receiver::Instance(inst_id)) =
                self.resolve_receiver(&selector, &frame.context)
            {
                if let Some(inst) = self.world.instances.get(&inst_id) {
                    return Ok(Value::Int(inst.get_alarm(index.unwrap_or(0))));
                }
            }
        }

        // Fast path for indexed argument[i] reads: out-of-bounds returns undefined (GMS2.3).
        if let (Some(idx), ArgKind::Array) = (index, arg_kind) {
            if instruction.variable_access() != 0x90
                && !matches!(selector, Value::Struct(_))
                && matches!(selector.id(), -15 | -6 | -1 | -7)
            {
                let val = if let Some(arr) = &frame.args_array {
                    arr.borrow().get(idx).cloned().unwrap_or(Value::Undefined)
                } else if idx < frame.arg_len {
                    self.arg_stack[frame.arg_base + idx].clone()
                } else {
                    Value::Undefined
                };
                return Ok(val);
            }
        }

        let value = self.read_variable_fast(
            frame,
            &selector,
            sym_id,
            instruction.local_slot,
            arg_kind,
            inst_field,
            builtin_var,
        )?;
        if let Some(index) = index {
            if instruction.variable_access() == 0x90 {
                let container = if matches!(value, Value::Array(_)) {
                    value
                } else {
                    let contents = if matches!(value, Value::Undefined) {
                        Vec::new()
                    } else {
                        vec![value]
                    };
                    let container = Value::array(contents);
                    self.write_variable_fast(
                        frame,
                        &selector,
                        sym_id,
                        instruction.local_slot,
                        arg_kind,
                        inst_field,
                        builtin_var,
                        container.clone(),
                    )?;
                    container
                };
                return array_subcontainer(&container, index);
            }
            return array_get(&value, index);
        }
        Ok(value)
    }

    fn store_variable(&mut self, frame: &mut Frame, instruction: Instruction) -> Result<()> {
        let base = frame.stack_base;
        if instruction.first == Type::Short {
            let top = self.take_slot(base)?;
            let next = self.take_slot(base)?;
            let index = self.take_slot(base)?;
            let receiver = if instruction.immediate == 5 {
                None
            } else {
                Some(self.take_slot(base)?)
            };
            self.op_stack.push(top);
            if let Some(r) = receiver {
                self.op_stack.push(r);
            }
            self.op_stack.push(index);
            self.op_stack.push(next);
            return Ok(());
        }
        let sym_id = instruction
            .symbol
            .ok_or_else(|| Error::new("missing symbol"))?;
        let (scope, arg_kind, inst_field, builtin_var) = {
            let sym = &self.program.symbols[sym_id];
            (
                instruction_scope(instruction, sym),
                sym.arg_kind,
                sym.inst_field,
                sym.builtin_var,
            )
        };
        let early_value = if instruction.first == Type::Int {
            Some(self.pop_slot(base, instruction.second)?)
        } else {
            None
        };
        let (selector, index) = self.variable_location(base, instruction, scope)?;
        let value = match early_value {
            Some(value) => value,
            None => self.pop_slot(base, instruction.second)?,
        };
        if let Some(index) = index {
            let cow = self.pending_array_owner.take().is_some();
            if !matches!(selector, Value::Struct(_)) {
                let target_scope = selector.id();
                if target_scope == -3 || (0..INSTANCE_BASE).contains(&target_scope) {
                    let targets = self.world.select(target_scope);
                    for inst_id in targets {
                        if inst_field == Some(InstField::Alarm) {
                            if let Some(inst) = self.world.instances.get_mut(&inst_id) {
                                inst.set_alarm(index, value.id());
                            }
                            continue;
                        }
                        let inst_sel = Value::Int(inst_id);
                        let mut array = self.read_variable_fast(
                            frame,
                            &inst_sel,
                            sym_id,
                            instruction.local_slot,
                            arg_kind,
                            inst_field,
                            builtin_var,
                        )?;
                        if !matches!(array, Value::Array(_)) {
                            let contents = if matches!(array, Value::Undefined) {
                                Vec::new()
                            } else {
                                vec![array]
                            };
                            array = Value::array(contents);
                            self.write_variable_fast(
                                frame,
                                &inst_sel,
                                sym_id,
                                instruction.local_slot,
                                arg_kind,
                                inst_field,
                                builtin_var,
                                array.clone(),
                            )?;
                        } else if cow {
                            if let Value::Array(ref rc) = array {
                                if std::rc::Rc::strong_count(rc) > 2 {
                                    let cloned = rc.borrow().clone();
                                    array = Value::array(cloned);
                                    self.write_variable_fast(
                                        frame,
                                        &inst_sel,
                                        sym_id,
                                        instruction.local_slot,
                                        arg_kind,
                                        inst_field,
                                        builtin_var,
                                        array.clone(),
                                    )?;
                                }
                            }
                        }
                        array_set(&array, index, value.clone())?;
                    }
                    return Ok(());
                }
            }
            // Fast path for indexed alarm[i] = val on an instance
            if inst_field == Some(InstField::Alarm) {
                if let Ok(Receiver::Instance(inst_id)) =
                    self.resolve_receiver(&selector, &frame.context)
                {
                    if let Some(inst) = self.world.instances.get_mut(&inst_id) {
                        inst.set_alarm(index, value.id());
                        return Ok(());
                    }
                }
            }
            let mut array = self.read_variable_fast(
                frame,
                &selector,
                sym_id,
                instruction.local_slot,
                arg_kind,
                inst_field,
                builtin_var,
            )?;
            if !matches!(array, Value::Array(_)) {
                let contents = if matches!(array, Value::Undefined) {
                    Vec::new()
                } else {
                    vec![array]
                };
                array = Value::array(contents);
                self.write_variable_fast(
                    frame,
                    &selector,
                    sym_id,
                    instruction.local_slot,
                    arg_kind,
                    inst_field,
                    builtin_var,
                    array.clone(),
                )?;
            } else if cow {
                if let Value::Array(ref rc) = array {
                    if std::rc::Rc::strong_count(rc) > 2 {
                        let cloned = rc.borrow().clone();
                        array = Value::array(cloned);
                        self.write_variable_fast(
                            frame,
                            &selector,
                            sym_id,
                            instruction.local_slot,
                            arg_kind,
                            inst_field,
                            builtin_var,
                            array.clone(),
                        )?;
                    }
                }
            }
            return array_set(&array, index, value);
        }
        self.write_variable_fast(
            frame,
            &selector,
            sym_id,
            instruction.local_slot,
            arg_kind,
            inst_field,
            builtin_var,
            value,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn read_variable_fast(
        &mut self,
        frame: &mut Frame,
        selector: &Value,
        sym_id: usize,
        local_slot: u16,
        arg_kind: ArgKind,
        inst_field: Option<InstField>,
        builtin_var: Option<crate::program::BuiltinVar>,
    ) -> Result<Value> {
        if !matches!(selector, Value::Struct(_)) {
            let scope = selector.id();
            if arg_kind != ArgKind::None && matches!(scope, -15 | -6 | -1 | -7) {
                if let Some(val) = self.read_arg_kind(frame, arg_kind) {
                    return Ok(val);
                }
            }
            match scope {
                -7 => {
                    if local_slot != u16::MAX && usize::from(local_slot) < frame.fast_locals {
                        return Ok(
                            self.locals_stack[frame.locals_base + usize::from(local_slot)].clone(),
                        );
                    }
                    let name = self.program.symbols[sym_id].name.as_ref();
                    return Ok(frame
                        .overflow_locals
                        .as_ref()
                        .and_then(|m| m.get(name))
                        .cloned()
                        .unwrap_or_default());
                }
                -16 => {
                    let name = self.program.symbols[sym_id].name.as_ref();
                    return Ok(self
                        .statics
                        .get(&frame.code)
                        .and_then(|s| s.borrow().get_inherited(name))
                        .unwrap_or_default());
                }
                -5 => {
                    let name = self.program.symbols[sym_id].name.as_ref();
                    return Ok(self.globals.get(name).cloned().unwrap_or_default());
                }
                -1 | -6 => {
                    if let Some(bvar) = builtin_var {
                        if let Some(val) =
                            self.world
                                .get_builtin_field(bvar, &frame.context, &self.program.info)
                        {
                            return Ok(val);
                        }
                    }
                    // Direct fast path for Receiver::Instance(id) on self
                    if let Receiver::Instance(inst_id) = frame.context.this {
                        if let Some(field) = inst_field {
                            if field == InstField::Alarm {
                                if let Some(inst) = self.world.instances.get_mut(&inst_id) {
                                    return Ok(Value::Array(inst.ensure_alarm_array()));
                                }
                            } else if let Some(val) = self.world.get_instance_field(inst_id, field)
                            {
                                return Ok(val);
                            }
                        }
                        let name = self.program.symbols[sym_id].name.as_ref();
                        if let Some(val) = self
                            .world
                            .instances
                            .get(&inst_id)
                            .and_then(|inst| inst.vars.get(name))
                            .cloned()
                        {
                            return Ok(val);
                        }
                        if scope == -6 {
                            if let Some(val) = self
                                .statics
                                .get(&frame.code)
                                .and_then(|s| s.borrow().get_inherited(name))
                            {
                                return Ok(val);
                            }
                        }
                        return Ok(Value::Undefined);
                    }
                }
                _ => {}
            }
        }
        // Reading a field of an object that currently has no instances (e.g. Ch3 Knight
        // `obj_knight_circle` drawing after `obj_growtangle` was destroyed): yield 0 instead of
        // aborting the whole tick.
        let receiver = match self.resolve_receiver(selector, &frame.context) {
            Ok(receiver) => receiver,
            Err(_) if Self::is_object_selector(selector) => return Ok(Value::Real(0.0)),
            Err(err) => return Err(err),
        };
        if let Receiver::Instance(inst_id) = receiver {
            if let Some(field) = inst_field {
                if field == InstField::Alarm {
                    if let Some(inst) = self.world.instances.get_mut(&inst_id) {
                        return Ok(Value::Array(inst.ensure_alarm_array()));
                    }
                } else if let Some(val) = self.world.get_instance_field(inst_id, field) {
                    return Ok(val);
                }
            }
        }
        let name = self.program.symbols[sym_id].name.as_ref();
        Ok(self
            .get_member(&receiver, name)
            .or_else(|| {
                if !matches!(selector, Value::Struct(_)) && selector.id() == -6 {
                    self.statics
                        .get(&frame.code)
                        .and_then(|s| s.borrow().get_inherited(name))
                } else {
                    None
                }
            })
            .unwrap_or_default())
    }

    #[allow(clippy::too_many_arguments)]
    fn write_variable_fast(
        &mut self,
        frame: &mut Frame,
        selector: &Value,
        sym_id: usize,
        local_slot: u16,
        arg_kind: ArgKind,
        inst_field: Option<InstField>,
        builtin_var: Option<crate::program::BuiltinVar>,
        value: Value,
    ) -> Result<()> {
        if !matches!(selector, Value::Struct(_)) {
            let scope = selector.id();
            match scope {
                -7 => {
                    if local_slot != u16::MAX && usize::from(local_slot) < frame.fast_locals {
                        self.locals_stack[frame.locals_base + usize::from(local_slot)] = value;
                        return Ok(());
                    }
                    let name = self.program.symbols[sym_id].name.clone();
                    frame
                        .overflow_locals
                        .get_or_insert_with(FxHashMap::default)
                        .insert(name, value);
                    return Ok(());
                }
                -16 => {
                    let name = self.program.symbols[sym_id].name.clone();
                    let static_struct = self.get_or_create_static(frame.code);
                    static_struct.borrow_mut().insert(name, value);
                    return Ok(());
                }
                -5 => {
                    let name = self.program.symbols[sym_id].name.clone();
                    self.globals.insert(name, value);
                    return Ok(());
                }
                -15 | -6 if matches!(arg_kind, ArgKind::Index(_)) => {
                    let ArgKind::Index(index) = arg_kind else {
                        unreachable!()
                    };
                    let idx = usize::from(index);
                    if let Some(arr) = &frame.args_array {
                        return array_set(&Value::Array(arr.clone()), idx, value);
                    }
                    if idx < frame.arg_len {
                        self.arg_stack[frame.arg_base + idx] = value;
                    } else {
                        let arr = frame.materialize_args(&self.arg_stack);
                        array_set(&Value::Array(arr), idx, value)?;
                    }
                    return Ok(());
                }
                -1 | -6 => {
                    if let Some(bvar) = builtin_var {
                        if self.world.set_builtin_field(bvar, &value)? {
                            return Ok(());
                        }
                    }
                    if let Receiver::Instance(inst_id) = frame.context.this {
                        if let Some(field) = inst_field {
                            return self.world.set_instance_field(inst_id, field, value);
                        }
                        let name = self.program.symbols[sym_id].name.clone();
                        let inst = self
                            .world
                            .instances
                            .get_mut(&inst_id)
                            .ok_or_else(|| Error::new(format!("unknown instance {inst_id}")))?;
                        inst.vars.insert(name, value);
                        return Ok(());
                    }
                }
                _ => {}
            }
            if scope == -3 || (0..INSTANCE_BASE).contains(&scope) {
                let targets = self.world.select(scope);
                if let Some(field) = inst_field {
                    for inst_id in targets {
                        self.world
                            .set_instance_field(inst_id, field, value.clone())?;
                    }
                } else {
                    let name = self.program.symbols[sym_id].name.clone();
                    for inst_id in targets {
                        self.world
                            .set_instance_var(inst_id, name.clone(), value.clone())?;
                    }
                }
                return Ok(());
            }
        }
        let receiver = match self.resolve_receiver(selector, &frame.context) {
            Ok(receiver) => receiver,
            Err(_) if Self::is_object_selector(selector) => return Ok(()),
            Err(err) => return Err(err),
        };
        if let Receiver::Instance(inst_id) = receiver {
            if let Some(field) = inst_field {
                return self.world.set_instance_field(inst_id, field, value);
            }
        }
        let name = self.program.symbols[sym_id].name.clone();
        self.set_member(&receiver, name, value)
    }

    fn extended(&mut self, frame: &mut Frame, instruction: Instruction) -> Result<()> {
        let base = frame.stack_base;
        match instruction.immediate {
            -1 => {
                array_index(self.peek_slot(base)?.integer())?;
            }
            -2 | -4 => {
                let index = array_index(self.pop_slot(base, Type::Int)?.integer())?;
                let array = self.pop_slot(base, Type::Variable)?;
                let value = if instruction.immediate == -4 {
                    array_subcontainer(&array, index)?
                } else {
                    array_get(&array, index)?
                };
                self.push_slot(value, Type::Variable);
            }
            -3 => {
                self.pending_array_owner = None;
                let index = array_index(self.pop_slot(base, Type::Int)?.integer())?;
                let array = self.pop_slot(base, Type::Variable)?;
                let value = self.pop_slot(base, Type::Variable)?;
                array_set(&array, index, value)?;
            }
            -5 => {
                self.pending_array_owner = Some(self.pop_slot(base, Type::Int)?.integer());
            }
            -6 => self.push_slot(
                Value::Bool(self.static_initialized.contains(&frame.code)),
                Type::Bool,
            ),
            -7 => {
                self.static_initialized.insert(frame.code);
            }
            -8 => {
                if let Some(array) = self.op_stack[base..].iter().rev().find_map(|slot| {
                    matches!(slot.value, Value::Array(_)).then(|| slot.value.clone())
                }) {
                    frame.saved_arrays.push(array);
                }
            }
            -9 => {
                frame.saved_arrays.pop();
            }
            -10 => {
                let nullish = matches!(self.peek_slot(base)?, Value::Undefined);
                self.push_slot(Value::Bool(nullish), Type::Bool);
            }
            -11 => {
                let value = if instruction.symbol.is_some() {
                    self.literal(Instruction {
                        first: Type::Int,
                        ..instruction
                    })?
                } else {
                    Value::Asset(instruction.operand as u32)
                };
                self.push_slot(value, Type::Variable);
            }
            extension => {
                return Err(Error::new(format!(
                    "unsupported extended instruction {extension}"
                )));
            }
        }
        Ok(())
    }
}

#[inline(always)]
fn target(instruction: Instruction) -> Result<usize> {
    instruction
        .target
        .ok_or_else(|| Error::new("missing branch target"))
}

#[inline(always)]
pub(crate) fn array_index(index: i64) -> Result<usize> {
    usize::try_from(index)
        .ok()
        .filter(|index| *index < ARRAY_LIMIT)
        .ok_or_else(|| Error::new(format!("array index outside runtime limits ({index})")))
}

#[inline]
pub(crate) fn array_get(array: &Value, index: usize) -> Result<Value> {
    let Value::Array(array) = array else {
        return Err(Error::new("expected array"));
    };
    array
        .borrow()
        .get(index)
        .cloned()
        .ok_or_else(|| Error::new(format!("array index {index} out of bounds")))
}

#[inline]
pub(crate) fn array_set(array: &Value, index: usize, value: Value) -> Result<()> {
    let Value::Array(array) = array else {
        return Err(Error::new("expected array"));
    };
    let mut array = array.borrow_mut();
    if index >= array.len() {
        array.resize(index + 1, Value::Int(0));
    }
    array[index] = value;
    Ok(())
}

fn array_subcontainer(array: &Value, index: usize) -> Result<Value> {
    if let Ok(value @ Value::Array(_)) = array_get(array, index) {
        return Ok(value);
    }
    let value = Value::array(Vec::new());
    array_set(array, index, value.clone())?;
    Ok(value)
}

#[inline]
fn convert(value: Value, ty: Type) -> Result<Value> {
    Ok(match ty {
        Type::Variable => value,
        Type::Real | Type::Float => Value::Real(value.real()),
        Type::Long | Type::Unsigned => Value::Long(value.integer()),
        Type::Int | Type::Short | Type::Instance => Value::Int(value.id()),
        Type::Bool => Value::Bool(value.truth()),
        Type::String => Value::Text(Arc::from(value.to_string())),
        Type::Unknown(_) => return Err(Error::new(format!("unsupported conversion to {ty:?}"))),
    })
}

#[inline(always)]
fn promoted(left: Type, right: Type) -> Type {
    let rank = |kind| match kind {
        Type::Variable => (2, 0),
        Type::Real | Type::Float => (1, 1),
        Type::Long => (1, 0),
        Type::Int | Type::Short | Type::Instance | Type::Unsigned => (0, 2),
        Type::Bool => (0, 1),
        Type::String => (0, 0),
        Type::Unknown(_) => (0, 0),
    };
    if rank(left) >= rank(right) {
        left
    } else {
        right
    }
}

#[inline]
fn binary(op: Opcode, left: &Value, right: &Value, ty: Type) -> Result<Value> {
    use Opcode::*;
    if let (Value::Text(a), Value::Text(b)) = (left, right) {
        if op == Add {
            let mut s = String::with_capacity(a.len() + b.len());
            s.push_str(a);
            s.push_str(b);
            return Ok(Value::Text(Arc::from(s)));
        }
    }
    if op == Mul {
        if let (Value::Text(text), count) | (count, Value::Text(text)) = (left, right) {
            let count = count.integer().max(0) as usize;
            if text.len().saturating_mul(count) > 16 * 1024 * 1024 {
                return Err(Error::new("string length exceeds runtime limit"));
            }
            return Ok(Value::Text(Arc::from(text.repeat(count))));
        }
    }
    if matches!(op, And | Or | Xor)
        && (ty == Type::Bool || matches!((left, right), (Value::Bool(_), Value::Bool(_))))
    {
        let (a, b) = (left.truth(), right.truth());
        return Ok(Value::Bool(match op {
            And => a & b,
            Or => a | b,
            _ => a ^ b,
        }));
    }
    let ints = matches!(left, Value::Int(_) | Value::Long(_) | Value::Bool(_))
        && matches!(right, Value::Int(_) | Value::Long(_) | Value::Bool(_));
    if matches!(op, And | Or | Xor | Shl | Shr)
        || (op != Div && (ty.is_integral() || (ty == Type::Variable && ints)))
    {
        let (a, b) = (left.integer(), right.integer());
        let value = match op {
            Add => a.wrapping_add(b),
            Sub => a.wrapping_sub(b),
            Mul => a.wrapping_mul(b),
            Quotient => a
                .checked_div(b)
                .ok_or_else(|| Error::new("invalid integer division"))?,
            Mod => {
                if b == 0 {
                    return Err(Error::new("invalid integer modulo"));
                }
                a.wrapping_rem(b)
            }
            And => a & b,
            Or => a | b,
            Xor => a ^ b,
            Shl => a.wrapping_shl(b as u32),
            Shr => a.wrapping_shr(b as u32),
            _ => return Err(Error::new(format!("unsupported integer operator {op:?}"))),
        };
        let long = ty == Type::Long
            || matches!(op, Shl | Shr)
            || (ty == Type::Variable
                && (matches!(left, Value::Long(_)) || matches!(right, Value::Long(_))));
        return Ok(if long {
            Value::Long(value)
        } else {
            Value::Int(value as i32)
        });
    }
    let (a, b) = (left.real(), right.real());
    Ok(Value::Real(match op {
        Add => a + b,
        Sub => a - b,
        Mul => a * b,
        Div => a / b,
        Quotient => (a / b).trunc(),
        Mod => a % b,
        _ => return Err(Error::new(format!("unsupported numeric operator {op:?}"))),
    }))
}

#[inline(always)]
fn is_noone_value(value: &Value) -> bool {
    match value {
        Value::Int(-4) | Value::Long(-4) => true,
        Value::Real(v) => *v == -4.0,
        _ => false,
    }
}

#[inline(always)]
fn instance_id_candidate(value: &Value) -> Option<i32> {
    match value {
        Value::Int(id) if *id >= INSTANCE_BASE => Some(*id),
        Value::Long(id) if *id >= i64::from(INSTANCE_BASE) && *id <= i64::from(i32::MAX) => {
            Some(*id as i32)
        }
        Value::Real(v)
            if *v >= f64::from(INSTANCE_BASE) && *v <= f64::from(i32::MAX) && v.fract() == 0.0 =>
        {
            Some(*v as i32)
        }
        _ => None,
    }
}

#[inline]
fn compare(kind: u8, a: &Value, b: &Value, epsilon: f64) -> Result<bool> {
    let equal = a.equal(b, epsilon);
    if kind == 3 || kind == 4 {
        return Ok(if kind == 3 { equal } else { !equal });
    }
    let order = match (a, b) {
        _ if equal => Some(Ordering::Equal),
        (Value::Undefined, _) | (_, Value::Undefined) => None,
        (Value::Text(a), Value::Text(b)) => Some(a.cmp(b)),
        (a, b) if a.is_number() && b.is_number() => {
            if matches!(a, Value::Real(_)) || matches!(b, Value::Real(_)) {
                a.real().partial_cmp(&b.real())
            } else {
                Some(a.integer().cmp(&b.integer()))
            }
        }
        (a, b)
            if (a.is_number() || matches!(a, Value::Asset(_) | Value::Text(_)))
                && (b.is_number() || matches!(b, Value::Asset(_) | Value::Text(_))) =>
        {
            a.real().partial_cmp(&b.real())
        }
        _ => return Err(Error::new(format!("cannot compare {a} and {b}"))),
    };
    Ok(match kind {
        1 => order == Some(Ordering::Less),
        2 => matches!(order, Some(Ordering::Less | Ordering::Equal)),
        5 => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
        6 => order == Some(Ordering::Greater),
        _ => return Err(Error::new(format!("invalid comparison type {kind}"))),
    })
}
