//! Writes machine code for a plan.

use super::{
    FALSE, INT, NULL, THROWN, UNDEFINED, plan,
    plan::{Kind, Levels, Plan, State, Way, register},
    run::{self, Cause, Exit, Saved, Target},
};
use crate::{
    Context,
    vm::{
        CodeBlock,
        opcode::{Instruction, RegisterOperand},
    },
};
use cranelift_codegen::{
    ir::{
    AbiParam, Block, InstBuilder, MemFlagsData, Signature, StackSlot, StackSlotData, StackSlotKind,
    Type, Value,
    condcodes::{FloatCC, IntCC},
    types::{F64, I32, I64},
    },
    isa::{CallConv, TargetFrontendConfig},
};
use cranelift_frontend::{FunctionBuilder, Variable};
use rustc_hash::FxHashMap;
use std::rc::Rc;

/// A value pushed for a call that isn't on the interpreter's stack yet.
#[derive(Clone, Copy)]
enum Pushed {
    /// A register's value at that time.
    Known(Kind, Option<Value>),
    /// What a call returned.
    Returned(Value),
}

/// What the machine code stands for.
pub(super) enum Frame<'a> {
    /// The rest of a function the interpreter started.
    Loop,
    /// A whole function, called without an interpreter frame.
    Function {
        /// How many arguments it takes.
        arguments: u32,
        /// The last instruction that reads one.
        last_argument: Option<u32>,
        /// The functions that variables hold, by the instruction that reads them.
        names: &'a FxHashMap<u32, u64>,
        /// Where those variables are.
        places: &'a FxHashMap<u32, *const u64>,
        /// The machine code of those functions.
        targets: &'a FxHashMap<u64, Rc<Target>>,
    },
}

pub(super) struct Emitter<'a, 'b> {
    pub(super) builder: FunctionBuilder<'b>,
    pub(super) code: &'a CodeBlock,
    pub(super) plan: &'a Plan,
    pub(super) levels: &'a Levels,
    pub(super) frame: Frame<'a>,
    /// Whose code this is.
    pub(super) owner: run::Owner,
    pub(super) exits: Vec<Box<Exit>>,
    pub(super) convention: CallConv,
    pub(super) target: TargetFrontendConfig,
}

struct Values {
    context: Value,
    /// Where the interpreter's registers are, or how many more calls may nest.
    base: Variable,
    arguments: Vec<Value>,
    ints: Vec<Variable>,
    floats: Vec<Variable>,
    count: Variable,
    result: Variable,
    saved: StackSlot,
}

type Blocks = FxHashMap<u32, Block>;

/// The code can't be compiled.
pub(super) struct Refused;

type Done<T = ()> = Result<T, Refused>;

/// How many values can be handed to the interpreter.
const SAVED: usize = 96;

impl Emitter<'_, '_> {
    pub(super) fn emit(mut self, entry: u32, start: &State) -> Done<Vec<Box<Exit>>> {
        let framed = self.framed();
        let first = self.builder.create_block();
        self.builder.append_block_params_for_function_params(first);
        self.builder.switch_to_block(first);
        let parameters = self.builder.block_params(first).to_vec();

        let registers = start.kinds.len();
        let ints = (0..registers).map(|_| self.builder.declare_var(I32)).collect();
        let floats = (0..registers).map(|_| self.builder.declare_var(F64)).collect();
        let values = Values {
            context: parameters[0],
            base: self.builder.declare_var(I64),
            arguments: parameters[3..].to_vec(),
            ints,
            floats,
            count: self.builder.declare_var(I64),
            result: self.builder.declare_var(I64),
            saved: self.builder.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                (SAVED * 8) as u32,
                3,
            )),
        };
        // Loops get the registers and the count, functions their target and how deep they may go.
        let (base, count) = if framed {
            (parameters[1], parameters[2])
        } else {
            (parameters[2], self.long(0))
        };
        let nothing = self.long(UNDEFINED);
        self.builder.def_var(values.base, base);
        self.builder.def_var(values.count, count);
        self.builder.def_var(values.result, nothing);

        let blocks: Blocks = self
            .plan
            .blocks
            .keys()
            .map(|&pc| (pc, self.builder.create_block()))
            .collect();
        for (i, &kind) in start.kinds.iter().enumerate() {
            let i = i as u32;
            let value = match kind {
                Kind::Int | Kind::Bool => {
                    let bits = self.load(&values, i);
                    self.builder.ins().ireduce(I32, bits)
                }
                Kind::Float => {
                    let bits = self.load(&values, i);
                    self.builder.ins().bitcast(F64, MemFlagsData::new(), bits)
                }
                _ => continue,
            };
            self.define(&values, i, kind, Some(value));
        }
        self.go(&values, &blocks, start, entry)?;

        for (&pc, planned) in &self.plan.blocks {
            if !framed && planned.state.kinds.contains(&Kind::Any) {
                return Err(Refused);
            }
            self.builder.switch_to_block(blocks[&pc]);
            self.block(&values, &blocks, pc, planned)?;
        }
        self.builder.seal_all_blocks();
        self.builder.finalize(self.target);
        Ok(self.exits)
    }

    fn framed(&self) -> bool {
        matches!(self.frame, Frame::Loop)
    }

    fn level(&self, pc: u32) -> u8 {
        self.levels.get(&pc).copied().unwrap_or(0)
    }

    fn long(&mut self, value: u64) -> Value {
        self.builder.ins().iconst(I64, value as i64)
    }

    /// Where the interpreter's register is.
    fn place(&mut self, values: &Values, register: u32) -> Value {
        let base = self.builder.use_var(values.base);
        self.builder.ins().iadd_imm_s(base, i64::from(register) * 8)
    }

    fn load(&mut self, values: &Values, register: u32) -> Value {
        let base = self.builder.use_var(values.base);
        let offset = register as i32 * 8;
        self.builder.ins().load(I64, MemFlagsData::trusted(), base, offset)
    }

    fn call(
        &mut self,
        function: *const (),
        arguments: &[(Type, Value)],
        returns: Option<Type>,
    ) -> Option<Value> {
        let mut signature = Signature::new(self.convention);
        signature
            .params
            .extend(arguments.iter().map(|(kind, _)| AbiParam::new(*kind)));
        signature.returns.extend(returns.map(AbiParam::new));
        let signature = self.builder.import_signature(signature);
        let function = self.long(function.addr() as u64);
        let arguments = arguments.iter().map(|(_, value)| *value).collect::<Vec<_>>();
        let call = self.builder.ins().call_indirect(signature, function, &arguments);
        self.builder.inst_results(call).first().copied()
    }

    fn tag(&mut self, value: Value, tag: u64) -> Value {
        let wide = self.builder.ins().uextend(I64, value);
        let tag = self.long(tag);
        self.builder.ins().bor(wide, tag)
    }

    /// The value of a register that isn't in the interpreter's.
    fn current(&mut self, values: &Values, register: u32, kind: Kind) -> Option<Value> {
        match kind {
            Kind::Int | Kind::Bool => Some(self.builder.use_var(values.ints[register as usize])),
            Kind::Whole(value) => Some(self.builder.ins().iconst(I32, i64::from(value))),
            Kind::Float => Some(self.builder.use_var(values.floats[register as usize])),
            Kind::Same(_) | Kind::Any | Kind::Dead => None,
        }
    }

    /// Return an integer condition. Only zero is false, so integer payloads can be used as-is.
    fn truthy(&mut self, values: &Values, state: &State, register: u32) -> Done<Value> {
        let kind = state.kinds[register as usize];
        match kind {
            Kind::Int | Kind::Whole(_) | Kind::Bool => self.current(values, register, kind).ok_or(Refused),
            Kind::Float => {
                let value = self.current(values, register, kind).ok_or(Refused)?;
                let zero = self.builder.ins().f64const(0.0);
                Ok(self.builder.ins().fcmp(FloatCC::OrderedNotEqual, value, zero))
            }
            Kind::Same(NULL | UNDEFINED) => Ok(self.builder.ins().iconst(I32, 0)),
            Kind::Any if self.framed() => {
                let bits = self.load(values, register);
                let tag = self.builder.ins().ushr_imm_u(bits, 32);
                let is_int = self.builder.ins().icmp_imm_s(IntCC::Equal, tag, (INT >> 32) as i64);
                let integer = self.builder.create_block();
                let boxed = self.builder.create_block();
                let join = self.builder.create_block();
                self.builder.append_block_param(join, I32);
                self.builder.ins().brif(is_int, integer, &[], boxed, &[]);

                self.builder.switch_to_block(integer);
                let value = self.builder.ins().ireduce(I32, bits);
                self.builder.ins().jump(join, &[value.into()]);

                self.builder.switch_to_block(boxed);
                let place = self.place(values, register);
                let value = self.call(run::truthy as *const (), &[(I64, place)], Some(I32)).ok_or(Refused)?;
                self.builder.ins().jump(join, &[value.into()]);

                self.builder.switch_to_block(join);
                Ok(self.builder.block_params(join)[0])
            }
            _ => Err(Refused),
        }
    }

    /// The value the way the interpreter stores it. Objects aren't counted.
    fn boxed(&mut self, kind: Kind, value: Option<Value>) -> Done<Value> {
        Ok(match (kind, value) {
            (Kind::Int | Kind::Whole(_), Some(value)) => self.tag(value, INT),
            (Kind::Bool, Some(value)) => self.tag(value, FALSE),
            (Kind::Float, Some(value)) => {
                let bits = self.builder.ins().bitcast(I64, MemFlagsData::new(), value);
                let nan = self.builder.ins().fcmp(FloatCC::Unordered, value, value);
                let canonical = self.long(f64::NAN.to_bits());
                self.builder.ins().select(nan, canonical, bits)
            }
            (Kind::Same(bits), _) => self.long(bits),
            _ => return Err(Refused),
        })
    }

    /// Writes a register to the interpreter's, if it isn't there.
    fn store(&mut self, values: &Values, state: &mut State, register: u32) -> Done {
        let kind = state.kinds[register as usize];
        if state.stored >> register & 1 == 1 || matches!(kind, Kind::Dead | Kind::Any) {
            return Ok(());
        }
        let value = self.current(values, register, kind);
        let bits = self.boxed(kind, value)?;
        if state.plain >> register & 1 == 0 {
            let place = self.place(values, register);
            self.call(run::store as *const (), &[(I64, place), (I64, bits)], None);
        } else {
            let base = self.builder.use_var(values.base);
            let offset = register as i32 * 8;
            self.builder.ins().store(MemFlagsData::trusted(), bits, base, offset);
        }
        // Only functions without a frame know certain objects, so nothing here is one.
        state.stored |= 1 << register;
        state.plain |= 1 << register;
        Ok(())
    }

    fn set(
        &mut self,
        values: &Values,
        state: &mut State,
        dst: RegisterOperand,
        kind: Kind,
        value: Option<Value>,
    ) {
        state.set(register(dst), kind);
        self.define(values, register(dst), kind, value);
    }

    fn define(&mut self, values: &Values, register: u32, kind: Kind, value: Option<Value>) {
        if let Some(value) = value {
            let variables = if kind == Kind::Float {
                &values.floats
            } else {
                &values.ints
            };
            self.builder.def_var(variables[register as usize], value);
        }
    }

    /// Three registers in one number. There are never more than 64 here.
    fn registers(&mut self, [a, b, c]: [RegisterOperand; 3]) -> Value {
        self.long((register(a) | register(b) << 8 | register(c) << 16).into())
    }

    /// Hands over to the interpreter at `pc`, and ends the block.
    fn leave(
        &mut self,
        values: &Values,
        state: &State,
        pushed: &[Pushed],
        pc: u32,
        cause: Cause,
        seen: Option<Value>,
    ) -> Done {
        let mut saved = vec![self.builder.use_var(values.count)];
        let seen = seen.map(|bits| {
            saved.push(bits);
            1
        });

        let before = self.plan.live_after.get(&pc).copied().unwrap_or(u64::MAX);
        let (instruction, _) = self.code.bytecode.next_instruction(pc as usize);
        let live = match plan::effects(&instruction) {
            Some((reads, writes)) if self.code.find_handler(pc).is_none() => {
                before & !writes | reads
            }
            _ => u64::MAX,
        };
        let mut registers = Vec::new();
        for (i, &kind) in state.kinds.iter().enumerate() {
            let i = i as u32;
            if live >> i & 1 == 0 || (self.framed() && state.stored >> i & 1 == 1) {
                continue;
            }
            if let Kind::Same(bits) = kind {
                registers.push((i, Saved::Same(bits)));
            } else if !matches!(kind, Kind::Dead | Kind::Any) {
                let value = self.current(values, i, kind);
                registers.push((i, Saved::At(saved.len())));
                saved.push(self.boxed(kind, value)?);
            }
        }
        let mut stack = Vec::new();
        for pushed in pushed {
            let value = match *pushed {
                Pushed::Known(Kind::Same(bits), _) => {
                    stack.push(Saved::Same(bits));
                    continue;
                }
                Pushed::Known(kind, value) => self.boxed(kind, value)?,
                Pushed::Returned(bits) => bits,
            };
            stack.push(Saved::At(saved.len()));
            saved.push(value);
        }
        let mut arguments = Vec::new();
        if matches!(self.frame, Frame::Function { last_argument, .. } if last_argument >= Some(pc)) {
            for &argument in &values.arguments {
                arguments.push(Saved::At(saved.len()));
                saved.push(argument);
            }
        }
        if saved.len() > SAVED {
            return Err(Refused);
        }
        for (i, value) in saved.into_iter().enumerate() {
            let offset = i as i32 * 8;
            self.builder.ins().stack_store(I64, value, values.saved, offset);
        }

        let exit = Box::new(Exit {
            owner: self.owner,
            pc,
            cause,
            seen,
            registers,
            stack,
            arguments,
        });
        let place = self.long((&raw const *exit).addr() as u64);
        self.exits.push(exit);
        let saved = self.builder.ins().stack_addr(I64, values.saved, 0);
        let base = self.builder.use_var(values.base);
        let function = if self.framed() {
            run::leave as *const ()
        } else {
            run::finish as *const ()
        };
        let arguments = [(I64, values.context), (I64, place), (I64, saved), (I64, base)];
        let result = self.call(function, &arguments, Some(I64)).ok_or(Refused)?;
        self.builder.ins().return_(&[result]);
        Ok(())
    }

    /// Leaves unless `fine`.
    #[allow(clippy::too_many_arguments, reason = "everything leaving needs")]
    fn check(
        &mut self,
        values: &Values,
        state: &State,
        pushed: &[Pushed],
        pc: u32,
        fine: Value,
        cause: Cause,
        seen: Option<Value>,
    ) -> Done {
        let (next, cold) = (self.builder.create_block(), self.builder.create_block());
        self.builder.ins().brif(fine, next, &[], cold, &[]);
        self.builder.switch_to_block(cold);
        self.builder.set_cold_block(cold);
        self.leave(values, state, pushed, pc, cause, seen)?;
        self.builder.switch_to_block(next);
        Ok(())
    }

    /// Checks that a stored value is a number, and unpacks it.
    fn number(
        &mut self,
        values: &Values,
        state: &State,
        pushed: &[Pushed],
        pc: u32,
        bits: Value,
    ) -> Done<(Kind, Value)> {
        let tag = self.builder.ins().ushr_imm_u(bits, 32);
        let int = self.builder.ins().icmp_imm_s(IntCC::Equal, tag, (INT >> 32) as i64);
        if self.level(pc) == 0 {
            self.check(values, state, pushed, pc, int, Cause::Number, Some(bits))?;
            return Ok((Kind::Int, self.builder.ins().ireduce(I32, bits)));
        }
        let whole = self.builder.create_block();
        let other = self.builder.create_block();
        let next = self.builder.create_block();
        self.builder.append_block_param(next, F64);
        self.builder.ins().brif(int, whole, &[], other, &[]);

        self.builder.switch_to_block(whole);
        let int = self.builder.ins().ireduce(I32, bits);
        let float = self.builder.ins().fcvt_from_sint(F64, int);
        self.builder.ins().jump(next, &[float.into()]);

        // Everything that isn't a float has one of the seven highest tags.
        self.builder.switch_to_block(other);
        let tag = self.builder.ins().ushr_imm_u(bits, 48);
        let tag = self.builder.ins().iadd_imm_s(tag, -((INT >> 48) as i64));
        let fine = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::UnsignedGreaterThanOrEqual, tag, 7);
        self.check(values, state, pushed, pc, fine, Cause::Number, Some(bits))?;
        let float = self.builder.ins().bitcast(F64, MemFlagsData::new(), bits);
        self.builder.ins().jump(next, &[float.into()]);

        self.builder.switch_to_block(next);
        Ok((Kind::Float, self.builder.block_params(next)[0]))
    }

    /// The number in a register.
    fn operand(
        &mut self,
        values: &Values,
        state: &mut State,
        pushed: &[Pushed],
        pc: u32,
        operand: RegisterOperand,
    ) -> Done<(Kind, Value)> {
        let register = register(operand);
        let kind = state.kinds[register as usize];
        if kind == Kind::Any {
            let bits = self.load(values, register);
            let (kind, value) = self.number(values, state, pushed, pc, bits)?;
            plan::refine(state, register, kind);
            self.define(values, register, kind, Some(value));
            return Ok((kind, value));
        }
        let value = self.current(values, register, kind).ok_or(Refused)?;
        Ok((kind, value))
    }

    fn float(&mut self, (kind, value): (Kind, Value)) -> Value {
        if kind == Kind::Float {
            value
        } else {
            self.builder.ins().fcvt_from_sint(F64, value)
        }
    }

    fn int(&mut self, (kind, value): (Kind, Value)) -> Done<Value> {
        if kind == Kind::Float {
            return self
                .call(run::to_int as *const (), &[(F64, value)], Some(I32))
                .ok_or(Refused);
        }
        Ok(value)
    }

    /// Goes to another block after putting the registers where it expects them.
    fn go(&mut self, values: &Values, blocks: &Blocks, state: &State, to: u32) -> Done {
        let planned = self.plan.blocks.get(&to).ok_or(Refused)?;
        let mut state = state.clone();
        for i in 0..state.kinds.len() as u32 {
            if planned.live >> i & 1 == 0 {
                continue;
            }
            let from = state.kinds[i as usize];
            match planned.state.kinds[i as usize] {
                Kind::Any if !self.framed() => return Err(Refused),
                Kind::Any => self.store(values, &mut state, i)?,
                Kind::Float if from.is_int() => {
                    let value = self.current(values, i, from).ok_or(Refused)?;
                    let float = self.builder.ins().fcvt_from_sint(F64, value);
                    self.define(values, i, Kind::Float, Some(float));
                }
                _ => {}
            }
        }
        self.builder.ins().jump(blocks[&to], &[]);
        Ok(())
    }

    /// Calls a function that may move the interpreter's stack, and returns where it is, or 0.
    fn interpreter(
        &mut self,
        values: &Values,
        function: *const (),
        arguments: &[(Type, Value)],
    ) -> Done<Value> {
        let mut all = vec![(I64, values.context)];
        all.extend_from_slice(arguments);
        let base = self.call(function, &all, Some(I64)).ok_or(Refused)?;
        self.builder.def_var(values.base, base);
        Ok(base)
    }

    /// Puts pushed values on the interpreter's stack.
    fn flush(&mut self, values: &Values, pushed: &mut Vec<Pushed>) -> Done {
        for pushed in pushed.drain(..) {
            if !self.framed() {
                return Err(Refused);
            }
            let bits = match pushed {
                Pushed::Known(kind, value) => self.boxed(kind, value)?,
                Pushed::Returned(bits) => bits,
            };
            self.interpreter(values, run::push as *const (), &[(I64, bits)])?;
        }
        Ok(())
    }

    /// Takes the last pushed value, the way the interpreter stores it.
    fn pop(&mut self, values: &Values, pushed: &mut Vec<Pushed>) -> Done<Value> {
        match pushed.pop() {
            Some(Pushed::Known(kind, value)) => self.boxed(kind, value),
            Some(Pushed::Returned(bits)) => Ok(bits),
            None if self.framed() => self
                .call(run::pop as *const (), &[(I64, values.context)], Some(I64))
                .ok_or(Refused),
            None => Err(Refused),
        }
    }

    /// Ends this code early if `stop`, with the interpreter already being where it should.
    fn stop(&mut self, stop: Value, result: u64) {
        let (next, cold) = (self.builder.create_block(), self.builder.create_block());
        self.builder.ins().brif(stop, cold, &[], next, &[]);
        self.builder.switch_to_block(cold);
        self.builder.set_cold_block(cold);
        let result = self.long(result);
        self.builder.ins().return_(&[result]);
        self.builder.switch_to_block(next);
    }

    /// Pass integer operands directly, spilling them only if the write needs the VM.
    /// No array or buffer address survives the call.
    fn integer_store(
        &mut self,
        values: &Values,
        state: &State,
        pc: u32,
        instruction: &Instruction,
    ) -> Done<bool> {
        let Instruction::SetPropertyByValue { value, key, receiver, object } = *instruction else {
            return Ok(false);
        };
        let (object, key, value) = (register(object), register(key), register(value));
        let key_kind = state.kinds[key as usize];
        let value_kind = state.kinds[value as usize];
        if register(receiver) != object || state.kinds[object as usize] != Kind::Any
            || !key_kind.is_int() || !value_kind.is_int()
        {
            return Ok(false);
        }

        let object = self.place(values, object);
        let key = self.current(values, key, key_kind).ok_or(Refused)?;
        let value = self.current(values, value, value_kind).ok_or(Refused)?;
        let args = [(I64, object), (I32, key), (I32, value)];
        let written = self.call(run::write_integer as *const (), &args, Some(I32)).ok_or(Refused)?;
        let next = self.builder.create_block();
        let fallback = self.builder.create_block();
        self.builder.ins().brif(written, next, &[], fallback, &[]);

        self.builder.switch_to_block(fallback);
        // Only the fallback stores the operands, so those stores cannot be assumed
        // at the join. The VM may move the stack, which updates values.base.
        self.step(values, &mut state.clone(), &mut Vec::new(), pc, instruction)?;
        self.builder.ins().jump(next, &[]);
        self.builder.switch_to_block(next);
        Ok(true)
    }

    /// Runs the interpreter's code for an instruction.
    fn step(
        &mut self,
        values: &Values,
        state: &mut State,
        pushed: &mut Vec<Pushed>,
        pc: u32,
        instruction: &Instruction,
    ) -> Done<Value> {
        self.flush(values, pushed)?;
        let reads = match plan::effects(instruction) {
            Some((reads, _)) if self.code.find_handler(pc).is_none() => reads,
            _ => u64::MAX,
        };
        for i in 0..state.kinds.len() as u32 {
            if reads >> i & 1 == 1 {
                self.store(values, state, i)?;
            }
        }
        let count = self.builder.use_var(values.count);
        let (_, next) = self.code.bytecode.next_instruction(pc as usize);
        let at = self.long(u64::from(pc) | (next as u64) << 32);
        let base = match *instruction {
            Instruction::GetPropertyByName { dst, value, ic_index } => {
                let registers = u64::from(register(dst)) | u64::from(register(value)) << 32;
                let registers = self.long(registers);
                let cache = self.long(u32::from(ic_index).into());
                let arguments = [(I64, registers), (I64, cache), (I64, at), (I64, count)];
                self.interpreter(values, run::get_property as *const (), &arguments)?
            }
            Instruction::SetPropertyByName { value, object, ic_index } => {
                let registers = u64::from(register(value)) | u64::from(register(object)) << 32;
                let registers = self.long(registers);
                let cache = self.long(u32::from(ic_index).into());
                let arguments = [(I64, registers), (I64, cache), (I64, at), (I64, count)];
                self.interpreter(values, run::set_property as *const (), &arguments)?
            }
            Instruction::Add { dst, lhs, rhs } => {
                let registers = self.registers([dst, lhs, rhs]);
                let arguments = [(I64, registers), (I64, at), (I64, count)];
                self.interpreter(values, run::add as *const (), &arguments)?
            }
            Instruction::GetPropertyByValue { dst, key, receiver, object }
                if register(receiver) == register(object) =>
            {
                let registers = self.registers([dst, key, object]);
                let arguments = [(I64, registers), (I64, at), (I64, count)];
                self.interpreter(values, run::get_element as *const (), &arguments)?
            }
            Instruction::SetPropertyByValue { value, key, receiver, object }
                if register(receiver) == register(object) =>
            {
                let registers = self.registers([value, key, object]);
                let arguments = [(I64, registers), (I64, at), (I64, count)];
                self.interpreter(values, run::set_element as *const (), &arguments)?
            }
            Instruction::Call { argument_count } => {
                let arguments = self.long(u32::from(argument_count).into());
                let arguments = [(I64, at), (I64, count), (I64, arguments)];
                self.interpreter(values, run::call as *const (), &arguments)?
            }
            _ => self.interpreter(values, run::step as *const (), &[(I64, at), (I64, count)])?,
        };
        let gone = self.builder.ins().icmp_imm_s(IntCC::Equal, base, 0);
        self.stop(gone, 0);
        Ok(base)
    }

    fn block(&mut self, values: &Values, blocks: &Blocks, start: u32, planned: &plan::Block) -> Done {
        let mut state = planned.state.clone();
        let mut pushed = Vec::new();
        let mut pc = start;
        loop {
            let (instruction, next) = self.code.bytecode.next_instruction(pc as usize);
            let next = next as u32;
            match plan::way(&instruction, &state, self.level(pc), self.framed()) {
                Way::Leave => {
                    return self.leave(values, &state, &pushed, pc, Cause::Expected, None);
                }
                Way::Step if pushed.is_empty() && self.integer_store(values, &state, pc, &instruction)? => {}
                Way::Step => {
                    let base = self.step(values, &mut state, &mut pushed, pc, &instruction)?;
                    if let Some(target) = plan::target(&instruction) {
                        // The lowest bit says whether the interpreter jumped.
                        let jumped = self.builder.ins().band_imm_s(base, 1);
                        let base = self.builder.ins().band_imm_s(base, -2);
                        self.builder.def_var(values.base, base);
                        return self.branch(values, blocks, &state, jumped, target, next);
                    }
                    let writes = plan::effects(&instruction).map_or(0, |(_, writes)| writes);
                    for i in 0..state.kinds.len() as u32 {
                        if writes >> i & 1 == 1 {
                            state.set(i, Kind::Any);
                        }
                    }
                }
                Way::Inline(kind) => {
                    let place = Place { pc, next, blocks };
                    if self.inline(values, &mut state, &mut pushed, &place, &instruction, kind)? {
                        return Ok(());
                    }
                }
            }
            if pc == planned.end {
                self.flush(values, &mut pushed)?;
                return self.go(values, blocks, &state, next);
            }
            pc = next;
        }
    }

    fn branch(
        &mut self,
        values: &Values,
        blocks: &Blocks,
        state: &State,
        condition: Value,
        yes: u32,
        no: u32,
    ) -> Done {
        let (a, b) = (self.builder.create_block(), self.builder.create_block());
        self.builder.ins().brif(condition, a, &[], b, &[]);
        self.builder.switch_to_block(a);
        self.go(values, blocks, state, yes)?;
        self.builder.switch_to_block(b);
        self.go(values, blocks, state, no)
    }

    /// Writes an instruction without the interpreter. Returns whether it ended the block.
    #[allow(clippy::too_many_lines, reason = "one arm per group of instructions")]
    fn inline(
        &mut self,
        values: &Values,
        state: &mut State,
        pushed: &mut Vec<Pushed>,
        &Place { pc, next, blocks }: &Place<'_>,
        instruction: &Instruction,
        kind: Kind,
    ) -> Done<bool> {
        use Instruction as I;
        macro_rules! operand {
            ($operand:expr) => {
                self.operand(values, state, pushed, pc, $operand)?
            };
        }
        macro_rules! check {
            ($fine:expr) => {{
                let fine = $fine;
                self.check(values, state, pushed, pc, fine, Cause::Overflow, None)?
            }};
        }
        match *instruction {
            I::StoreZero { dst }
            | I::StoreOne { dst }
            | I::StoreInt8 { dst, .. }
            | I::StoreInt16 { dst, .. }
            | I::StoreInt32 { dst, .. } => {
                let value = self.current(values, register(dst), kind);
                self.set(values, state, dst, kind, value);
            }
            I::StoreFloat { dst, .. }
            | I::StoreDouble { dst, .. }
            | I::StoreNan { dst }
            | I::StorePositiveInfinity { dst }
            | I::StoreNegativeInfinity { dst } => {
                let value = match *instruction {
                    I::StoreFloat { value, .. } => f64::from(value),
                    I::StoreDouble { value, .. } => value,
                    I::StorePositiveInfinity { .. } => f64::INFINITY,
                    I::StoreNegativeInfinity { .. } => f64::NEG_INFINITY,
                    _ => f64::NAN,
                };
                let value = self.builder.ins().f64const(value);
                self.set(values, state, dst, kind, Some(value));
            }
            I::StoreTrue { dst } | I::StoreFalse { dst } => {
                let value = i64::from(matches!(instruction, I::StoreTrue { .. }));
                let value = self.builder.ins().iconst(I32, value);
                self.set(values, state, dst, kind, Some(value));
            }
            I::StoreNull { dst } | I::StoreUndefined { dst } => {
                self.set(values, state, dst, kind, None);
            }
            I::Move { dst, src } => {
                if kind == Kind::Any && register(dst) != register(src) {
                    // The same array is often copied to the same temporary every iteration.
                    // Compare the representation, not JS equality (notably +0 and -0).
                    let old = self.load(values, register(dst));
                    let new = self.load(values, register(src));
                    let same = self.builder.ins().icmp(IntCC::Equal, old, new);
                    let copy = self.builder.create_block();
                    let done = self.builder.create_block();
                    self.builder.ins().brif(same, done, &[], copy, &[]);
                    self.builder.switch_to_block(copy);
                    let to = self.place(values, register(dst));
                    let from = self.place(values, register(src));
                    self.call(run::copy as *const (), &[(I64, to), (I64, from)], None);
                    self.builder.ins().jump(done, &[]);
                    self.builder.switch_to_block(done);
                }
                let value = self.current(values, register(src), kind);
                self.set(values, state, dst, kind, value);
            }
            I::Add { dst, lhs, rhs }
            | I::Sub { dst, lhs, rhs }
            | I::Mul { dst, lhs, rhs }
            | I::Mod { dst, lhs, rhs } => {
                let (a, b) = (operand!(lhs), operand!(rhs));
                if kind == Kind::Float {
                    let (a, b) = (self.float(a), self.float(b));
                    let value = match instruction {
                        I::Add { .. } => self.builder.ins().fadd(a, b),
                        I::Sub { .. } => self.builder.ins().fsub(a, b),
                        I::Mul { .. } => self.builder.ins().fmul(a, b),
                        _ => self
                            .call(run::remainder as *const (), &[(F64, a), (F64, b)], Some(F64))
                            .ok_or(Refused)?,
                    };
                    self.set(values, state, dst, kind, Some(value));
                    return Ok(false);
                }
                let value = if matches!(instruction, I::Mod { .. }) {
                    // The remainder of a negative number may be -0.
                    check!(self.builder.ins().icmp_imm_s(
                        IntCC::SignedGreaterThanOrEqual,
                        a.1,
                        0
                    ));
                    if let Kind::Whole(divisor @ 1..) = b.0 {
                        self.modulo(a.1, divisor as u32)
                    } else {
                        check!(self.builder.ins().icmp_imm_s(IntCC::SignedGreaterThan, b.1, 0));
                        self.builder.ins().urem(a.1, b.1)
                    }
                } else {
                    let (value, overflow) = match instruction {
                        I::Add { .. } => self.builder.ins().sadd_overflow(a.1, b.1),
                        I::Sub { .. } => self.builder.ins().ssub_overflow(a.1, b.1),
                        _ => self.builder.ins().smul_overflow(a.1, b.1),
                    };
                    check!(self.builder.ins().icmp_imm_s(IntCC::Equal, overflow, 0));
                    let positive = |kind| matches!(kind, Kind::Whole(1..));
                    if matches!(instruction, I::Mul { .. }) && !positive(a.0) && !positive(b.0) {
                        // 0 * -1 is -0, which no integer is.
                        let signs = self.builder.ins().bor(a.1, b.1);
                        let some = self.builder.ins().icmp_imm_s(IntCC::NotEqual, value, 0);
                        let plus = self.builder.ins().icmp_imm_s(
                            IntCC::SignedGreaterThanOrEqual,
                            signs,
                            0,
                        );
                        check!(self.builder.ins().bor(some, plus));
                    }
                    value
                };
                self.set(values, state, dst, kind, Some(value));
            }
            I::Div { dst, lhs, rhs } => {
                let (a, b) = (operand!(lhs), operand!(rhs));
                let (a, b) = (self.float(a), self.float(b));
                let value = self.builder.ins().fdiv(a, b);
                self.set(values, state, dst, kind, Some(value));
            }
            I::BitAnd { dst, lhs, rhs }
            | I::BitOr { dst, lhs, rhs }
            | I::BitXor { dst, lhs, rhs }
            | I::ShiftLeft { dst, lhs, rhs }
            | I::ShiftRight { dst, lhs, rhs }
            | I::UnsignedShiftRight { dst, lhs, rhs } => {
                let (a, b) = (operand!(lhs), operand!(rhs));
                let (a, b) = (self.int(a)?, self.int(b)?);
                let mut value = match instruction {
                    I::BitAnd { .. } => self.builder.ins().band(a, b),
                    I::BitOr { .. } => self.builder.ins().bor(a, b),
                    I::BitXor { .. } => self.builder.ins().bxor(a, b),
                    I::ShiftLeft { .. } => self.builder.ins().ishl(a, b),
                    I::ShiftRight { .. } => self.builder.ins().sshr(a, b),
                    _ => self.builder.ins().ushr(a, b),
                };
                if kind == Kind::Float {
                    value = self.builder.ins().fcvt_from_uint(F64, value);
                } else if matches!(instruction, I::UnsignedShiftRight { .. }) {
                    check!(self.builder.ins().icmp_imm_s(
                        IntCC::SignedGreaterThanOrEqual,
                        value,
                        0
                    ));
                }
                self.set(values, state, dst, kind, Some(value));
            }
            I::Inc { dst, src } | I::Dec { dst, src } => {
                let a = operand!(src);
                let up = matches!(instruction, I::Inc { .. });
                let value = if kind == Kind::Float {
                    let a = self.float(a);
                    let one = self.builder.ins().f64const(if up { 1.0 } else { -1.0 });
                    self.builder.ins().fadd(a, one)
                } else {
                    let last = i64::from(if up { i32::MAX } else { i32::MIN });
                    check!(self.builder.ins().icmp_imm_s(IntCC::NotEqual, a.1, last));
                    self.builder.ins().iadd_imm_s(a.1, if up { 1 } else { -1 })
                };
                self.set(values, state, dst, kind, Some(value));
            }
            I::Neg { value: place } => {
                let a = operand!(place);
                let value = if kind == Kind::Float {
                    let a = self.float(a);
                    self.builder.ins().fneg(a)
                } else {
                    // Neither 0 nor the smallest integer has an opposite.
                    let rest = self.builder.ins().band_imm_s(a.1, i64::from(i32::MAX));
                    check!(self.builder.ins().icmp_imm_s(IntCC::NotEqual, rest, 0));
                    self.builder.ins().ineg(a.1)
                };
                self.set(values, state, place, kind, Some(value));
            }
            I::Pos { value: place } => {
                let a = operand!(place);
                let value = if kind == Kind::Float { self.float(a) } else { a.1 };
                self.set(values, state, place, kind, Some(value));
            }
            I::BitNot { value: place } => {
                let a = operand!(place);
                let a = self.int(a)?;
                let value = self.builder.ins().bnot(a);
                self.set(values, state, place, kind, Some(value));
            }
            I::LogicalNot { value: place } => {
                let truthy = self.truthy(values, state, register(place))?;
                let value = self.builder.ins().icmp_imm_s(IntCC::Equal, truthy, 0);
                let value = self.builder.ins().uextend(I32, value);
                self.set(values, state, place, kind, Some(value));
            }
            I::Eq { dst, lhs, rhs }
            | I::StrictEq { dst, lhs, rhs }
            | I::NotEq { dst, lhs, rhs }
            | I::StrictNotEq { dst, lhs, rhs }
            | I::LessThan { dst, lhs, rhs }
            | I::LessThanOrEq { dst, lhs, rhs }
            | I::GreaterThan { dst, lhs, rhs }
            | I::GreaterThanOrEq { dst, lhs, rhs } => {
                let (a, b) = (operand!(lhs), operand!(rhs));
                let value = self.compare(instruction, a, b);
                let value = self.builder.ins().uextend(I32, value);
                self.set(values, state, dst, kind, Some(value));
            }
            I::Jump { address } => {
                self.flush(values, pushed)?;
                self.go(values, blocks, state, address.as_u32())?;
                return Ok(true);
            }
            I::JumpIfNotLessThan { address, lhs, rhs }
            | I::JumpIfNotLessThanOrEqual { address, lhs, rhs }
            | I::JumpIfNotGreaterThan { address, lhs, rhs }
            | I::JumpIfNotGreaterThanOrEqual { address, lhs, rhs }
            | I::JumpIfNotEqual { address, lhs, rhs } => {
                let (a, b) = (operand!(lhs), operand!(rhs));
                self.flush(values, pushed)?;
                let stay = self.compare(instruction, a, b);
                self.branch(values, blocks, state, stay, next, address.as_u32())?;
                return Ok(true);
            }
            I::JumpIfTrue { address, value } | I::JumpIfFalse { address, value }
            | I::LogicalAnd { address, value } | I::LogicalOr { address, value } => {
                let value = self.truthy(values, state, register(value))?;
                self.flush(values, pushed)?;
                let (yes, no) = if matches!(instruction, I::JumpIfTrue { .. } | I::LogicalOr { .. }) {
                    (address.as_u32(), next)
                } else {
                    (next, address.as_u32())
                };
                self.branch(values, blocks, state, value, yes, no)?;
                return Ok(true);
            }
            I::IncrementLoopIteration => {
                let count = self.builder.use_var(values.count);
                let offset = std::mem::offset_of!(Context, vm.runtime_limits.loop_iteration) as i32;
                let limit =
                    self.builder
                        .ins()
                        .load(I64, MemFlagsData::trusted(), values.context, offset);
                let fine = self
                    .builder
                    .ins()
                    .icmp(IntCC::UnsignedLessThanOrEqual, count, limit);
                self.check(values, state, pushed, pc, fine, Cause::Expected, None)?;
                let count = self.builder.ins().iadd_imm_s(count, 1);
                self.builder.def_var(values.count, count);
            }
            I::PushFromRegister { src } => {
                let kind = state.kinds[register(src) as usize];
                if kind == Kind::Any {
                    self.flush(values, pushed)?;
                    let place = self.long(u64::from(register(src)));
                    self.interpreter(values, run::push_register as *const (), &[(I64, place)])?;
                } else {
                    let value = self.current(values, register(src), kind);
                    pushed.push(Pushed::Known(kind, value));
                }
            }
            I::Pop => {
                if matches!(pushed.last(), Some(Pushed::Known(..))) {
                    pushed.pop();
                } else {
                    let bits = self.pop(values, pushed)?;
                    self.call(run::discard as *const (), &[(I64, bits)], None);
                }
            }
            I::PopIntoRegister { dst } => {
                if let Some(&Pushed::Known(known, Some(value))) = pushed.last()
                    && (known == kind || (kind == Kind::Int && known.is_int()))
                {
                    pushed.pop();
                    self.set(values, state, dst, kind, Some(value));
                    return Ok(false);
                }
                let bits = self.pop(values, pushed)?;
                if kind == Kind::Any {
                    let place = self.place(values, register(dst));
                    let arguments = [(I64, place), (I64, bits)];
                    self.call(run::store as *const (), &arguments, None);
                    state.set(register(dst), Kind::Any);
                    return Ok(false);
                }
                pushed.push(Pushed::Returned(bits));
                let (kind, value) = self.number(values, state, pushed, pc, bits)?;
                pushed.pop();
                self.set(values, state, dst, kind, Some(value));
            }
            I::GetArgument { index, dst } => {
                let index = u32::from(index) as usize;
                let bits = *values.arguments.get(index).ok_or(Refused)?;
                let (kind, value) = self.number(values, state, pushed, pc, bits)?;
                self.set(values, state, dst, kind, Some(value));
            }
            I::GetName { dst, .. } => {
                let Frame::Function { names, places, .. } = self.frame else {
                    return Err(Refused);
                };
                let object = *names.get(&pc).ok_or(Refused)?;
                let place = *places.get(&pc).ok_or(Refused)?;
                // The variable stays where it is until `eval` adds others beside it.
                let changes = self.long(super::environment_changes_place().addr() as u64);
                let changes = self.builder.ins().load(I32, MemFlagsData::trusted(), changes, 0);
                let now = i64::from(super::environment_changes());
                let same = self.builder.ins().icmp_imm_s(IntCC::Equal, changes, now);
                self.check(values, state, pushed, pc, same, Cause::Gone, None)?;
                let place = self.long(place.addr() as u64);
                let bits = self.builder.ins().load(I64, MemFlagsData::trusted(), place, 0);
                let expected = self.long(object);
                let same = self.builder.ins().icmp(IntCC::Equal, bits, expected);
                self.check(values, state, pushed, pc, same, Cause::Gone, None)?;
                self.set(values, state, dst, Kind::Same(object), None);
            }
            I::Call { argument_count } => {
                if self.framed() {
                    if u32::from(argument_count) == 1
                        && let [Pushed::Known(kind, Some(value))] = pushed[..]
                        && (kind.is_int() || kind == Kind::Float)
                    {
                        let x = self.float((kind, value));
                        let args = [(I64, values.context), (F64, x)];
                        let result = self.call(run::unary_math as *const (), &args, Some(I64)).ok_or(Refused)?;
                        let miss = self.builder.ins().icmp_imm_s(IntCC::Equal, result, UNDEFINED as i64);
                        let normal = self.builder.create_block();
                        let done = self.builder.create_block();
                        self.builder.append_block_param(done, I64);
                        self.builder.ins().brif(miss, normal, &[], done, &[result.into()]);

                        // Only the normal call may move the stack or spill registers.
                        // Keep the pre-call register state valid on both paths.
                        self.builder.switch_to_block(normal);
                        self.step(values, &mut state.clone(), pushed, pc, instruction)?;
                        let result = self.pop(values, pushed)?;
                        self.builder.ins().jump(done, &[result.into()]);
                        self.builder.switch_to_block(done);
                        pushed.push(Pushed::Returned(self.builder.block_params(done)[0]));
                    } else {
                        self.step(values, state, pushed, pc, instruction)?;
                    }
                } else {
                    let count = u32::from(argument_count) as usize;
                    self.call_function(values, state, pushed, pc, count)?;
                }
            }
            I::SetAccumulator { src } => {
                let kind = state.kinds[register(src) as usize];
                if matches!(kind, Kind::Same(bits) if bits != UNDEFINED && bits != NULL) {
                    return Err(Refused);
                }
                let value = self.current(values, register(src), kind);
                let bits = self.boxed(kind, value)?;
                self.builder.def_var(values.result, bits);
            }
            I::CheckReturn => {}
            I::Return => {
                let bits = self.builder.use_var(values.result);
                self.builder.ins().return_(&[bits]);
                return Ok(true);
            }
            _ => return Err(Refused),
        }
        Ok(false)
    }

    /// Calls another compiled function without an interpreter frame.
    fn call_function(
        &mut self,
        values: &Values,
        state: &State,
        pushed: &mut Vec<Pushed>,
        pc: u32,
        count: usize,
    ) -> Done {
        let Frame::Function { targets, .. } = self.frame else {
            return Err(Refused);
        };
        let start = pushed.len().checked_sub(count + 2).ok_or(Refused)?;
        let [
            Pushed::Known(Kind::Same(UNDEFINED), _),
            Pushed::Known(Kind::Same(function), _),
            ref arguments @ ..,
        ] = pushed[start..]
        else {
            return Err(Refused);
        };
        let target = Rc::clone(targets.get(&function).ok_or(Refused)?);
        if target.arguments as usize != count {
            return Err(Refused);
        }
        let arguments = arguments.to_vec();

        let rest = self.builder.use_var(values.base);
        let more = self.builder.ins().icmp_imm_s(IntCC::SignedGreaterThan, rest, 1);
        self.check(values, state, pushed, pc, more, Cause::Expected, None)?;
        let native = self.long(Rc::as_ptr(&target).addr() as u64);
        let entry = self.builder.ins().load(I64, MemFlagsData::trusted(), native, 0);
        let rest = self.builder.ins().iadd_imm_s(rest, -1);
        let mut passed = vec![values.context, native, rest];
        for argument in arguments {
            passed.push(match argument {
                // These might be something that has to be counted.
                Pushed::Known(Kind::Same(bits), _) if bits != UNDEFINED && bits != NULL => {
                    return Err(Refused);
                }
                Pushed::Returned(_) => return Err(Refused),
                Pushed::Known(kind, value) => self.boxed(kind, value)?,
            });
        }
        let signature = super::signature(self.convention, count);
        let signature = self.builder.import_signature(signature);
        let call = self.builder.ins().call_indirect(signature, entry, &passed);
        let bits = self.builder.inst_results(call)[0];
        pushed.truncate(start);

        // The exception is already noted, and functions with handlers aren't compiled.
        let expected = self.long(THROWN);
        let thrown = self.builder.ins().icmp(IntCC::Equal, bits, expected);
        self.stop(thrown, THROWN);
        pushed.push(Pushed::Returned(bits));
        Ok(())
    }

    fn compare(&mut self, instruction: &Instruction, a: (Kind, Value), b: (Kind, Value)) -> Value {
        use Instruction as I;
        let (int, float) = match instruction {
            I::LessThan { .. } | I::JumpIfNotLessThan { .. } => {
                (IntCC::SignedLessThan, FloatCC::LessThan)
            }
            I::LessThanOrEq { .. } | I::JumpIfNotLessThanOrEqual { .. } => {
                (IntCC::SignedLessThanOrEqual, FloatCC::LessThanOrEqual)
            }
            I::GreaterThan { .. } | I::JumpIfNotGreaterThan { .. } => {
                (IntCC::SignedGreaterThan, FloatCC::GreaterThan)
            }
            I::GreaterThanOrEq { .. } | I::JumpIfNotGreaterThanOrEqual { .. } => {
                (IntCC::SignedGreaterThanOrEqual, FloatCC::GreaterThanOrEqual)
            }
            I::NotEq { .. } | I::StrictNotEq { .. } => (IntCC::NotEqual, FloatCC::NotEqual),
            _ => (IntCC::Equal, FloatCC::Equal),
        };
        if a.0.is_int() && b.0.is_int() {
            return self.builder.ins().icmp(int, a.1, b.1);
        }
        let (a, b) = (self.float(a), self.float(b));
        self.builder.ins().fcmp(float, a, b)
    }

    /// The remainder of a non-negative integer, without dividing.
    fn modulo(&mut self, value: Value, divisor: u32) -> Value {
        if divisor.is_power_of_two() {
            return self.builder.ins().band_imm_s(value, i64::from(divisor - 1));
        }
        // With k = 31 + ceil(log2(d)) and m = floor(2^k / d) + 1, the error m * d - 2^k is at most
        // d, which is at most 2^(k - 31), so x * m >> k is exactly x / d for every x below 2^31.
        // And m is at most 2^32, so the product fits in 63 bits.
        let shift = 63 - (divisor - 1).leading_zeros();
        let factor = (1_u64 << shift) / u64::from(divisor) + 1;
        let wide = self.builder.ins().uextend(I64, value);
        let factor = self.long(factor);
        let product = self.builder.ins().imul(wide, factor);
        let quotient = self.builder.ins().ushr_imm_u(product, i64::from(shift));
        let quotient = self.builder.ins().ireduce(I32, quotient);
        let whole = self.builder.ins().imul_imm_u(quotient, i64::from(divisor));
        self.builder.ins().isub(value, whole)
    }
}

/// Where an instruction is.
struct Place<'a> {
    pc: u32,
    next: u32,
    blocks: &'a Blocks,
}
