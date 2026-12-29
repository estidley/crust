//! What machine code calls back into.

use super::{Jit, THROWN, plan};
use crate::{
    Context, JsObject, JsResult, JsValue,
    builtins::{
        Array, Math, Number,
        array::fast,
        number::f64_to_int32,
        typed_array::{element_at, set_number_at},
    },
    native_function::{NativeFunctionObject, NativeFunctionPointer},
    vm::{
        CompletionRecord,
        opcode::{Call, OPCODE_HANDLERS, known_property, write_known_property},
    },
};
use arrayvec::ArrayVec;
use std::{
    cell::{Cell, RefCell},
    ops::ControlFlow,
};

/// A compiled function, called with its arguments instead of through the interpreter.
#[repr(C)]
pub(crate) struct Target {
    /// The machine code. Callers read it every time, because better code may replace it.
    pub(super) entry: Cell<*const u8>,
    pub(super) arguments: u32,
    /// The function this was compiled for, which keeps the variables it reads alive.
    pub(super) function: JsObject,
    /// The address of the environment it was compiled for, if it reads variables.
    pub(super) environment: Cell<Option<usize>>,
    pub(super) levels: RefCell<plan::Levels>,
    /// How often the interpreter had to take over.
    pub(super) exits: Cell<u32>,
    pub(super) versions: Cell<u32>,
    pub(super) given_up: Cell<bool>,
}

/// Whose code an exit is in.
#[derive(Clone, Copy)]
pub(super) enum Owner {
    /// The code's address and the instruction its loop starts at.
    Loop(usize, u32),
    Function(*const Target),
}

/// Why the interpreter takes over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Cause {
    /// Something isn't the kind of number it was taken for.
    Number,
    /// The result isn't an integer.
    Overflow,
    /// A variable has changed.
    Gone,
    /// Only the interpreter can do this.
    Expected,
}

pub(super) enum Saved {
    Same(u64),
    /// The position among the saved values.
    At(usize),
}

/// How to continue in the interpreter. The first saved value is the loop count.
pub(super) struct Exit {
    pub(super) owner: Owner,
    pub(super) pc: u32,
    pub(super) cause: Cause,
    /// The position of the value that was something else.
    pub(super) seen: Option<usize>,
    pub(super) registers: Vec<(u32, Saved)>,
    pub(super) stack: Vec<Saved>,
    pub(super) arguments: Vec<Saved>,
}

/// The value with these bits, taking over the reference it holds.
pub(super) fn owned(bits: u64) -> JsValue {
    // SAFETY: Machine code only passes on bits that came from values.
    unsafe { std::mem::transmute::<u64, JsValue>(bits) }
}

/// The bits of a value, which keep its reference.
pub(super) fn bits(value: JsValue) -> u64 {
    // SAFETY: Values are 64 bits, and any bits are a valid integer.
    unsafe { std::mem::transmute::<JsValue, u64>(value) }
}

/// The value with these bits, which somebody else also holds.
fn shared(bits: u64) -> JsValue {
    let value = std::mem::ManuallyDrop::new(owned(bits));
    JsValue::clone(&value)
}

impl Exit {
    fn value(&self, saved: &Saved, values: *const u64) -> JsValue {
        match *saved {
            Saved::Same(bits) => shared(bits),
            // SAFETY: The machine code saved a value at every position an exit names.
            Saved::At(index) => owned(unsafe { *values.add(index) }),
        }
    }

    /// Fills in the interpreter's frame on top.
    fn restore(&self, context: &mut Context, values: *const u64) {
        for (register, saved) in &self.registers {
            let value = self.value(saved, values);
            context.vm.set_register(*register as usize, value);
        }
        for saved in &self.stack {
            let value = self.value(saved, values);
            context.vm.stack.push(value);
        }
        let frame = context.vm.frame_mut();
        frame.pc = self.pc;
        // SAFETY: The first saved value is the count.
        frame.loop_iteration_count = unsafe { *values };
    }

    /// Which level the instruction needs from now on.
    fn learn(&self, levels: &mut plan::Levels, values: *const u64) {
        let level = levels.entry(self.pc).or_default();
        *level = match self.seen {
            // SAFETY: The machine code saved a value at every position an exit names.
            Some(index) if !super::is_number(unsafe { *values.add(index) }) => 2,
            _ => *level + 1,
        };
    }
}

/// The interpreter's registers.
fn base(context: &mut Context) -> u64 {
    let start = context.vm.frame().rp as usize;
    // SAFETY: A frame's registers are on the stack.
    unsafe { context.vm.stack.stack.as_mut_ptr().add(start) }.addr() as u64
}

/// Leaves the code of a loop.
pub(super) extern "C" fn leave(
    context: &mut Context,
    exit: &Exit,
    values: *const u64,
    _base: u64,
) -> u64 {
    exit.restore(context, values);
    if let Owner::Loop(code, pc) = exit.owner
        && let Some(jit) = &mut context.vm.jit
    {
        jit.left_loop((code, pc), exit.cause, |levels| exit.learn(levels, values));
    }
    0
}

/// Finishes a function in the interpreter, and returns what it returns.
pub(super) extern "C" fn finish(
    context: &mut Context,
    exit: &Exit,
    values: *const u64,
    rest: u64,
) -> u64 {
    let Owner::Function(target) = exit.owner else {
        unreachable!("loops are left instead")
    };
    // SAFETY: Whoever runs the code of a function holds it.
    let target = unsafe { &*target };
    if !target.given_up.get() {
        let again = match exit.cause {
            Cause::Number | Cause::Overflow => {
                exit.learn(&mut target.levels.borrow_mut(), values);
                true
            }
            Cause::Gone => {
                target.give_up();
                false
            }
            Cause::Expected => {
                target.exits.set(target.exits.get() + 1);
                if target.exits.get() > 1000 {
                    target.give_up();
                }
                false
            }
        };
        if again && !Jit::improve(target, context) {
            target.give_up();
        }
    }
    let arguments = exit
        .arguments
        .iter()
        .map(|saved| exit.value(saved, values))
        .collect::<Vec<_>>();
    run(context, target, rest, &arguments, |context| {
        exit.restore(context, values);
    })
}

/// Runs a whole function in the interpreter.
fn run(
    context: &mut Context,
    target: &Target,
    rest: u64,
    arguments: &[JsValue],
    prepare: impl FnOnce(&mut Context),
) -> u64 {
    let depth = context.vm.host_call_depth;
    let frames = context.vm.frames.len();
    let height = context.vm.stack.stack.len();
    // Calls between compiled functions have no frames, but count as calls.
    let calls = context.vm.runtime_limits.recursion_limit() - rest as usize;
    context.vm.host_call_depth = calls.saturating_sub(frames - 1);

    let result = enter(context, target, arguments).and_then(|()| {
        prepare(context);
        context.vm.frame_mut().set_exit_early(true);
        context.vm.host_call_depth += 1;
        let result = context.run().consume();
        context.vm.pop_frame();
        result
    });
    context.vm.host_call_depth = depth;
    match result {
        Ok(value) => bits(value),
        Err(error) => {
            context.vm.stack.stack.truncate(height);
            context.vm.pending_exception = Some(error);
            THROWN
        }
    }
}

/// Makes an interpreter frame for a function.
fn enter(context: &mut Context, target: &Target, arguments: &[JsValue]) -> JsResult<()> {
    let function = target.function.clone();
    context.vm.stack.push(JsValue::undefined());
    context.vm.stack.push(function.clone());
    for i in 0..target.arguments as usize {
        let argument = arguments.get(i).cloned().unwrap_or_default();
        context.vm.stack.push(argument);
    }
    function.__call__(target.arguments as usize).resolve(context)?;
    Ok(())
}

impl Target {
    /// Uses the interpreter from now on.
    pub(super) fn give_up(&self) {
        extern "C" fn none(context: &mut Context, target: &Target, rest: u64) -> u64 {
            run(context, target, rest, &[], |_| {})
        }
        extern "C" fn one(context: &mut Context, target: &Target, rest: u64, a: u64) -> u64 {
            run(context, target, rest, &[owned(a)], |_| {})
        }
        extern "C" fn two(c: &mut Context, target: &Target, rest: u64, a: u64, b: u64) -> u64 {
            run(c, target, rest, &[owned(a), owned(b)], |_| {})
        }
        extern "C" fn three(
            context: &mut Context,
            target: &Target,
            rest: u64,
            a: u64,
            b: u64,
            c: u64,
        ) -> u64 {
            run(context, target, rest, &[owned(a), owned(b), owned(c)], |_| {})
        }
        let entry = match self.arguments {
            0 => none as *const u8,
            1 => one as *const u8,
            2 => two as *const u8,
            _ => three as *const u8,
        };
        self.entry.set(entry);
        self.given_up.set(true);
    }

    /// Calls the function. The arguments don't hold references.
    pub(super) fn call(&self, context: &mut Context, rest: u64, arguments: &[u64]) -> u64 {
        type None = extern "C" fn(&mut Context, &Target, u64) -> u64;
        type One = extern "C" fn(&mut Context, &Target, u64, u64) -> u64;
        type Two = extern "C" fn(&mut Context, &Target, u64, u64, u64) -> u64;
        type Three = extern "C" fn(&mut Context, &Target, u64, u64, u64, u64) -> u64;
        let entry = self.entry.get();
        // SAFETY: The entry takes as many arguments as the function does.
        unsafe {
            match *arguments {
                [] => std::mem::transmute::<*const u8, None>(entry)(context, self, rest),
                [a] => std::mem::transmute::<*const u8, One>(entry)(context, self, rest, a),
                [a, b] => std::mem::transmute::<*const u8, Two>(entry)(context, self, rest, a, b),
                [a, b, c, ..] => {
                    std::mem::transmute::<*const u8, Three>(entry)(context, self, rest, a, b, c)
                }
            }
        }
    }
}

/// Runs the interpreter's code for one instruction. Returns where the registers are, plus 1 if it
/// jumped, or 0 if this code can't go on.
pub(super) extern "C" fn step(context: &mut Context, at: u64, count: u64) -> u64 {
    let (pc, next) = (at as u32, (at >> 32) as u32);
    let frames = context.vm.frames.len();
    let frame = context.vm.frame_mut();
    frame.pc = pc;
    frame.loop_iteration_count = count;
    let opcode = frame.code_block.bytecode.bytes[pc as usize];
    if let ControlFlow::Break(record) = OPCODE_HANDLERS[opcode as usize](context, pc as usize) {
        return stopped(context, record);
    }
    if context.vm.frames.len() != frames {
        return 0;
    }
    let frame = context.vm.frame();
    if frame.pc == next {
        return base(context);
    }
    // It either jumped, or threw something this function catches.
    let (instruction, _) = frame.code_block.bytecode.next_instruction(pc as usize);
    if plan::target(&instruction) == Some(frame.pc) {
        return base(context) | 1;
    }
    0
}

/// Reads a property of a value whose shape was seen here before. Anything else is left to `step`.
pub(super) extern "C" fn get_property(
    context: &mut Context,
    registers: u64,
    cache: u64,
    at: u64,
    count: u64,
) -> u64 {
    let (dst, value) = (registers as u32 as usize, (registers >> 32) as usize);
    let value = context.vm.get_register(value);
    if let Some(property) = known_property(value, cache as usize, context) {
        context.vm.set_register(dst, property);
        return base(context);
    }
    step(context, at, count)
}

/// Writes a property of an object whose shape was seen here before. Anything else is left to `step`.
pub(super) extern "C" fn set_property(
    context: &mut Context,
    registers: u64,
    cache: u64,
    at: u64,
    count: u64,
) -> u64 {
    let (value, object) = (registers as u32 as usize, (registers >> 32) as usize);
    let (value, object) = (
        context.vm.get_register(value),
        context.vm.get_register(object),
    );
    if write_known_property(value, object, cache as usize, context).is_some() {
        return base(context);
    }
    step(context, at, count)
}

/// Reads an element of a list or a typed array. Anything else is left to `step`.
pub(super) extern "C" fn get_element(context: &mut Context, registers: u64, at: u64, count: u64) -> u64 {
    let [dst, key, object, ..] = registers.to_le_bytes().map(usize::from);
    if let Some(element) = known_element(key, object, context) {
        context.vm.set_register(dst, element);
        return base(context);
    }
    step(context, at, count)
}

/// Joins text. Any other sum is left to `step`.
pub(super) extern "C" fn add(context: &mut Context, registers: u64, at: u64, count: u64) -> u64 {
    let [dst, a, b, ..] = registers.to_le_bytes().map(usize::from);
    let joined = if dst == a {
        context
            .vm
            .get_register(a)
            .join_in_place(context.vm.get_register(b))
    } else {
        context.vm.get_register(a).join(context.vm.get_register(b))
    };
    if let Some(joined) = joined {
        context.vm.set_register(dst, joined.into());
        return base(context);
    }
    step(context, at, count)
}

fn known_element(key: usize, object: usize, context: &Context) -> Option<JsValue> {
    let index = u32::try_from(context.vm.get_register(key).as_i32()?).ok()?;
    let object = context.vm.get_register(object).object_ref()?;
    if object.is_array() {
        return object.borrow().properties().get_dense_property(index);
    }
    element_at(&object, index)
}

/// Writes an element of a list or a typed array. Anything else is left to `step`.
pub(super) extern "C" fn set_element(context: &mut Context, registers: u64, at: u64, count: u64) -> u64 {
    let [value, key, object, ..] = registers.to_le_bytes().map(usize::from);
    if write_element(value, key, object, context).is_some() {
        return base(context);
    }
    step(context, at, count)
}

fn write_element(value: usize, key: usize, object: usize, context: &Context) -> Option<()> {
    let index = u32::try_from(context.vm.get_register(key).as_i32()?).ok()?;
    let object = context.vm.get_register(object);
    let value = context.vm.get_register(value);
    write_index(object, index, value).then_some(())
}

/// A miss has no side effects. The caller can still execute the original instruction.
pub(super) extern "C" fn write_integer(object: &JsValue, key: i32, value: i32) -> u32 {
    u32::from(key >= 0 && write_index(object, key as u32, &JsValue::from(value)))
}

#[inline]
fn write_index(object: &JsValue, index: u32, value: &JsValue) -> bool {
    let Some(object) = object.object_ref() else {
        return false;
    };
    if object.is_array() {
        let mut object = object.borrow_mut();
        object.extensible && object.properties_mut().set_dense_property(index, value)
    } else {
        set_number_at(&object, index, value)
    }
}

fn stopped(context: &mut Context, record: CompletionRecord) -> u64 {
    if let Some(jit) = &mut context.vm.jit {
        jit.record = Some(record);
    }
    0
}

/// Try a non-throwing numeric call with the argument still in a machine register.
/// A miss leaves both the receiver and callee on the stack for a normal call.
pub(super) extern "C" fn unary_math(context: &mut Context, x: f64) -> u64 {
    let Some(function) = context.vm.stack.stack.last()
        .and_then(JsValue::object_ref)
        .and_then(|object| object.downcast_ref::<NativeFunctionObject>()?.plain(context))
    else {
        return super::UNDEFINED;
    };
    let is = |builtin: NativeFunctionPointer| std::ptr::fn_addr_eq(function, builtin);
    let result = if is(Math::sqrt) {
        x.sqrt()
    } else if is(Math::abs) {
        x.abs()
    } else if is(Math::floor) {
        x.floor()
    } else if is(Math::ceil) {
        x.ceil()
    } else if is(Math::trunc) {
        x.trunc()
    } else if is(Math::sin) {
        x.sin()
    } else if is(Math::cos) {
        x.cos()
    } else {
        return super::UNDEFINED;
    };
    let stack = &mut context.vm.stack.stack;
    stack.truncate(stack.len() - 2);
    bits(JsValue::from(result))
}

/// Calls a builtin function the short way. Returns `None` for any other function.
///
/// Such a function can't look at the interpreter, or can't run any script with these arguments, so
/// it doesn't need to be on record while it runs.
fn call_short(count: usize, context: &mut Context) -> Option<JsResult<()>> {
    let start = context.vm.stack.stack.len() - count - 2;
    let [this, function, arguments @ ..] = &context.vm.stack.stack[start..] else {
        return None;
    };
    let function = function.object_ref()?;
    let function = function.downcast_ref::<NativeFunctionObject>()?;
    // Whole numbers are what most scripts make text of.
    let radix = match arguments {
        [] => Some(10),
        [radix] => radix.as_i32().filter(|radix| (2..=36).contains(radix)),
        _ => None,
    };
    let result = if let (Some(number), Some(radix)) = (this.as_i32(), radix)
        && function.f.is(Number::to_string)
    {
        if radix == 10 {
            JsValue::new(crate::JsString::from(number))
        } else {
            JsValue::new(Number::to_js_string_radix(f64::from(number), radix as u8))
        }
    } else if let Some(plain) = function.plain(context) {
        drop(function);
        return call_plain(plain, count, context);
    } else if function.f.is(Array::push) {
        JsValue::new(fast::push(&this.as_object()?, arguments, context)?)
    } else {
        return None;
    };
    drop(function);
    context.vm.stack.stack.truncate(start);
    context.vm.stack.push(result);
    Some(Ok(()))
}

fn call_plain(
    function: NativeFunctionPointer,
    count: usize,
    context: &mut Context,
) -> Option<JsResult<()>> {
    let mut arguments = ArrayVec::<JsValue, 8>::new();
    if count > arguments.capacity() {
        return None;
    }
    let start = context.vm.stack.stack.len() - count;
    arguments.extend(context.vm.stack.stack.drain(start..));
    context.vm.stack.pop();
    let this = context.vm.stack.pop();
    Some(function(&this, &arguments, context).map(|result| context.vm.stack.push(result)))
}

/// Calls a function and waits for it. Returns the same as `step`.
pub(super) extern "C" fn call(context: &mut Context, at: u64, count: u64, arguments: u64) -> u64 {
    let frames = context.vm.frames.len();
    let frame = context.vm.frame_mut();
    frame.loop_iteration_count = count;
    frame.pc = (at >> 32) as u32;
    let called = call_short(arguments as usize, context)
        .unwrap_or_else(|| Call::operation((arguments as u32).into(), context));
    let error = match called {
        Ok(()) if context.vm.frames.len() == frames => return base(context),
        Ok(()) => {
            context.vm.frames[frames].set_exit_early(true);
            context.vm.host_call_depth += 1;
            let result = context.run().consume();
            context.vm.host_call_depth -= 1;
            context.vm.pop_frame();
            match result {
                Ok(value) => {
                    context.vm.stack.push(value);
                    return base(context);
                }
                Err(error) => error,
            }
        }
        Err(error) => error,
    };
    match context.handle_error(error) {
        ControlFlow::Continue(()) => 0,
        ControlFlow::Break(record) => stopped(context, record),
    }
}

/// Pushes a value and its reference.
pub(super) extern "C" fn push(context: &mut Context, value: u64) -> u64 {
    context.vm.stack.push(owned(value));
    base(context)
}

pub(super) extern "C" fn push_register(context: &mut Context, register: u64) -> u64 {
    let value = context.vm.get_register(register as usize).clone();
    context.vm.stack.push(value);
    base(context)
}

pub(super) extern "C" fn pop(context: &mut Context) -> u64 {
    bits(context.vm.stack.pop())
}

pub(super) extern "C" fn discard(value: u64) {
    drop(owned(value));
}

pub(super) extern "C" fn truthy(value: &JsValue) -> u32 {
    u32::from(value.to_boolean())
}

/// Writes a value and its reference to a register.
pub(super) extern "C" fn store(register: &mut JsValue, value: u64) {
    *register = owned(value);
}

pub(super) extern "C" fn copy(to: *mut JsValue, from: *const JsValue) {
    // SAFETY: Both are registers, and the old value is dropped after the new one is copied.
    unsafe {
        let value = (*from).clone();
        *to = value;
    }
}

pub(super) extern "C" fn to_int(value: f64) -> i32 {
    f64_to_int32(value)
}

pub(super) extern "C" fn remainder(a: f64, b: f64) -> f64 {
    (a % b).copysign(a)
}
