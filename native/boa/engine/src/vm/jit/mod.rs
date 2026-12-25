//! Compiles scripts that run often to machine code.
//!
//! The interpreter counts calls and loop iterations. What gets hot is compiled in one of two ways:
//!
//! - A **loop** takes over the interpreter's frame in the middle of a function. Numbers live in
//!   machine registers, everything else stays in the interpreter's, and instructions without
//!   machine code of their own run the interpreter's code for them.
//! - A **function** that only works with numbers and calls others like it gets its arguments and
//!   returns its result directly, without a frame.
//!
//! Both assume that numbers are integers until they aren't. Then the interpreter takes over where
//! the machine code was, and the code is compiled again without that assumption.
//!
//! Compiling a loop takes milliseconds. Another thread can do most of that, while the interpreter
//! goes on with the loop.

mod emit;
mod helper;
mod plan;
mod run;

use self::{
    emit::{Emitter, Frame},
    plan::{Kind, Levels, Plan, State},
    run::{Cause, Exit, Owner, Target},
};
use super::{CodeBlock, CompletionRecord};
use crate::{
    Context, JsObject, JsResult, JsValue,
    builtins::function::OrdinaryFunction,
    error::RuntimeLimitError,
    vm::opcode::Instruction,
};
use boa_gc::Gc;
use cranelift_codegen::{
    ir::{AbiParam, Signature, types::I64},
    isa::{CallConv, OwnedTargetIsa},
    settings::{self, Configurable},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{Module, ModuleReloc, default_libcall_names};
use rustc_hash::FxHashMap;
use std::{
    cell::{Cell, RefCell},
    cmp::Ordering,
    ops::ControlFlow,
    rc::Rc,
    sync::{
        atomic::{self, AtomicU32},
        mpsc,
    },
};

pub(crate) use run::Target as Compiled;

// How values are stored. These match `value::inner::nan_boxed`, which the tests check.
const INT: u64 = 0x7FF9 << 48;
const FALSE: u64 = 0x7FFA << 48;
const NULL: u64 = 0x7FFB << 48;
const UNDEFINED: u64 = NULL | 1;
const OBJECT: u64 = 0x7FFC << 48;
/// What functions return after noting an exception. No value looks like this.
const THROWN: u64 = NULL | 2;

const _: () = assert!(size_of::<JsValue>() == 8);

/// Counts how often `eval` may have moved variables or added some that hide others.
static ENVIRONMENT_CHANGES: AtomicU32 = AtomicU32::new(0);

pub(crate) fn environment_changed() {
    ENVIRONMENT_CHANGES.fetch_add(1, atomic::Ordering::Relaxed);
}

fn environment_changes() -> u32 {
    ENVIRONMENT_CHANGES.load(atomic::Ordering::Relaxed)
}

fn environment_changes_place() -> *const u32 {
    ENVIRONMENT_CHANGES.as_ptr()
}

/// Whether these bits are a number.
fn is_number(bits: u64) -> bool {
    let tag = bits >> 48;
    !(0x7FFA..=0x7FFF).contains(&tag)
}

/// Whether these bits hold a reference that is counted.
fn is_counted(bits: u64) -> bool {
    (OBJECT >> 48..=0x7FFF).contains(&(bits >> 48))
}

fn peek(value: &JsValue) -> u64 {
    // SAFETY: Values are 64 bits.
    unsafe { *std::ptr::from_ref(value).cast::<u64>() }
}

/// The signature of compiled functions: the context, their `Target`, how many calls may nest, and
/// the arguments.
fn signature(convention: CallConv, arguments: usize) -> Signature {
    let mut signature = Signature::new(convention);
    signature
        .params
        .extend(std::iter::repeat_n(AbiParam::new(I64), 3 + arguments));
    signature.returns.push(AbiParam::new(I64));
    signature
}

type LoopEntry = extern "C" fn(&mut Context, *mut JsValue, u64) -> u64;

struct Loop {
    /// Keeps the address, which loops are found by, from being used again.
    _code: Gc<CodeBlock>,
    entry: Option<LoopEntry>,
    /// The number of the job that writes its code.
    job: Option<u64>,
    /// What the registers have to hold.
    kinds: Vec<Kind>,
    levels: Levels,
    versions: u32,
    given_up: bool,
    entered_at: u64,
    exits: u32,
    iterations: u64,
}

impl Loop {
    fn set_entry(&mut self, entry: Option<*const u8>) {
        // SAFETY: Code for loops takes the context, the registers and the count.
        self.entry =
            entry.map(|entry| unsafe { std::mem::transmute::<*const u8, LoopEntry>(entry) });
        self.given_up = entry.is_none();
    }
}

pub(crate) struct Jit {
    module: Option<JITModule>,
    isa: OwnedTargetIsa,
    builder: FunctionBuilderContext,
    /// What the other thread is writing, by the number of the job.
    jobs: FxHashMap<u64, Job>,
    last_job: u64,
    written: (mpsc::Sender<helper::Written>, mpsc::Receiver<helper::Written>),
    loops: FxHashMap<(usize, u32), Loop>,
    functions: Vec<Rc<Target>>,
    /// The code refers to these by address.
    exits: Vec<Vec<Box<Exit>>>,
    /// How the interpreter ended inside a loop's code.
    record: Option<CompletionRecord>,
}

/// A loop that waits for its code.
struct Job {
    key: (usize, u32),
    exits: Vec<Box<Exit>>,
}

impl std::fmt::Debug for Jit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jit")
            .field("loops", &self.loops.len())
            .field("functions", &self.functions.len())
            .finish_non_exhaustive()
    }
}

impl Drop for Jit {
    fn drop(&mut self) {
        if let Some(module) = self.module.take() {
            // SAFETY: A context isn't dropped while it runs, and nothing can enter the code
            // anymore: the loops are only here, and the functions gave up.
            unsafe { module.free_memory() };
        }
    }
}

/// After how many versions code stays with the interpreter.
const VERSIONS: u32 = 12;

impl Jit {
    fn new() -> Option<Self> {
        let mut flags = settings::builder();
        for (name, value) in [
            ("opt_level", "speed"),
            ("enable_verifier", if cfg!(debug_assertions) { "true" } else { "false" }),
            ("use_colocated_libcalls", "false"),
            ("is_pic", "false"),
        ] {
            flags.set(name, value).ok()?;
        }
        let isa = cranelift_native::builder()
            .ok()?
            .finish(settings::Flags::new(flags))
            .ok()?;
        Some(Self {
            module: Some(JITModule::new(JITBuilder::with_isa(
                isa.clone(),
                default_libcall_names(),
            ))),
            isa,
            builder: FunctionBuilderContext::new(),
            jobs: FxHashMap::default(),
            last_job: 0,
            written: mpsc::channel(),
            loops: FxHashMap::default(),
            functions: Vec::new(),
            exits: Vec::new(),
            record: None,
        })
    }

    /// The compiler, started when it's first needed.
    fn of(context: &mut Context) -> Option<&mut Self> {
        if !context.vm.compiler {
            return None;
        }
        if context.vm.jit.is_none() {
            context.vm.jit = Self::new().map(Box::new);
        }
        context.vm.jit.as_deref_mut()
    }

    /// Describes the machine code for a part of a script. [`helper::write`] makes it from that.
    fn describe(
        &mut self,
        code: &CodeBlock,
        entry: u32,
        start: &State,
        plan: &Plan,
        levels: &Levels,
        frame: Frame<'_>,
        owner: Owner,
    ) -> Option<(cranelift_codegen::Context, Vec<Box<Exit>>)> {
        let module = self.module.as_ref()?;
        let target = module.target_config();
        let convention = target.default_call_conv;
        let mut context = module.make_context();
        let arguments = match &frame {
            Frame::Loop => 0,
            Frame::Function { arguments, .. } => *arguments as usize,
        };
        context.func.signature = signature(convention, arguments);
        let emitter = Emitter {
            builder: FunctionBuilder::new(&mut context.func, &mut self.builder),
            code,
            plan,
            levels,
            frame,
            owner,
            exits: Vec::new(),
            convention,
            target,
        };
        let Ok(exits) = emitter.emit(entry, start) else {
            // A builder that didn't finish leaves things behind.
            self.builder = FunctionBuilderContext::new();
            return None;
        };
        Some((context, exits))
    }

    /// Makes written code callable.
    fn install(
        &mut self,
        context: &cranelift_codegen::Context,
        exits: Vec<Box<Exit>>,
    ) -> Option<*const u8> {
        let module = self.module.as_mut()?;
        let code = &context.compiled_code()?.buffer;
        let id = module.declare_anonymous_function(&context.func.signature).ok()?;
        let relocations = code.relocs().iter();
        let relocations = relocations
            .map(|relocation| ModuleReloc::from_mach_reloc(relocation, &context.func, id))
            .collect::<Vec<_>>();
        let alignment = u64::from(code.min_alignment);
        module.define_function_bytes(id, alignment, code.data(), &relocations).ok()?;
        module.finalize_definitions().ok()?;
        self.exits.push(exits);
        Some(module.get_finalized_function(id))
    }

    /// Lets the other thread write the code of a loop. Gives everything back if there is none.
    fn write_apart(
        &mut self,
        key: (usize, u32),
        context: cranelift_codegen::Context,
        exits: Vec<Box<Exit>>,
    ) -> Result<u64, (cranelift_codegen::Context, Vec<Box<Exit>>)> {
        let number = self.last_job + 1;
        let reply = self.written.0.clone();
        match helper::start(number, context, self.isa.clone(), reply) {
            Ok(()) => {
                self.last_job = number;
                self.jobs.insert(number, Job { key, exits });
                Ok(number)
            }
            Err(context) => Err((context, exits)),
        }
    }

    /// Takes what the other thread has finished.
    fn take_written(&mut self) {
        while let Ok(written) = self.written.1.try_recv() {
            let Some(job) = self.jobs.remove(&written.number) else {
                continue;
            };
            let entry = written.context.and_then(|context| self.install(&context, job.exits));
            if let Some(compiled) = self.loops.get_mut(&job.key)
                && compiled.job == Some(written.number)
            {
                compiled.job = None;
                compiled.set_entry(entry);
            }
        }
    }

    fn left_loop(&mut self, key: (usize, u32), cause: Cause, learn: impl FnOnce(&mut Levels)) {
        let Some(compiled) = self.loops.get_mut(&key) else {
            return;
        };
        match cause {
            Cause::Number | Cause::Overflow => {
                learn(&mut compiled.levels);
                compiled.entry = None;
            }
            Cause::Gone | Cause::Expected => compiled.exits += 1,
        }
    }

    /// Compiles a function again after its levels changed.
    fn improve(target: &Target, context: &mut Context) -> bool {
        if target.versions.get() >= VERSIONS {
            return false;
        }
        target.versions.set(target.versions.get() + 1);
        compile_function(target, context).is_some()
    }
}

/// Continues a loop in machine code. The interpreter calls this after counting an iteration.
pub(crate) fn enter_loop(context: &mut Context) -> ControlFlow<CompletionRecord> {
    let frame = context.vm.frame();
    let (code, pc, count) = (&frame.code_block, frame.pc, frame.loop_iteration_count);
    let hot = count % 256 == 0;
    if !hot && !code.has_loops.get() {
        return ControlFlow::Continue(());
    }
    let key = (std::ptr::from_ref::<CodeBlock>(code).addr(), pc);
    let registers = code.register_count as usize;
    let start = frame.rp as usize;
    let fits = |compiled: &Loop, registers: &[JsValue]| {
        compiled.kinds.iter().zip(registers).all(|(kind, value)| match kind {
            Kind::Dead | Kind::Any => true,
            kind => *kind == kind_of(value),
        })
    };
    // Looking takes longer than an iteration.
    if count % 16 == 1
        && let Some(jit) = &mut context.vm.jit
        && !jit.jobs.is_empty()
    {
        jit.take_written();
    }
    let compiled = context.vm.jit.as_ref().and_then(|jit| jit.loops.get(&key));
    let entry = match compiled {
        Some(compiled) if compiled.given_up || compiled.job.is_some() => None,
        Some(compiled)
            if compiled.entry.is_some()
                && fits(compiled, &context.vm.stack.stack[start..start + registers]) =>
        {
            compiled.entry
        }
        Some(_) => compile_loop(context, key),
        None if hot => compile_loop(context, key),
        None => None,
    };
    let Some(entry) = entry else {
        return ControlFlow::Continue(());
    };
    if let Some(compiled) = context.vm.jit.as_mut().and_then(|jit| jit.loops.get_mut(&key)) {
        compiled.entered_at = count;
    }

    let frames = context.vm.frames.len();
    // SAFETY: A frame's registers are on the stack.
    let base = unsafe { context.vm.stack.stack.as_mut_ptr().add(start) };
    entry(context, base, count);

    let now = context.vm.frame().loop_iteration_count;
    let same_frame = context.vm.frames.len() == frames;
    if let Some(jit) = &mut context.vm.jit {
        if let Some(compiled) = jit.loops.get_mut(&key)
            && same_frame
        {
            // Going in and out costs more than a few iterations save.
            compiled.iterations += now.saturating_sub(count);
            if compiled.exits >= 500 {
                compiled.given_up = compiled.iterations < 2000;
                (compiled.exits, compiled.iterations) = (0, 0);
            }
        }
        if let Some(record) = jit.record.take() {
            return ControlFlow::Break(record);
        }
    }
    ControlFlow::Continue(())
}

fn kind_of(value: &JsValue) -> Kind {
    let bits = peek(value);
    match bits >> 48 {
        0x7FF9 => Kind::Int,
        0x7FFA => Kind::Bool,
        _ if is_number(bits) => Kind::Float,
        _ => Kind::Any,
    }
}

fn compile_loop(context: &mut Context, key: (usize, u32)) -> Option<LoopEntry> {
    let frame = context.vm.frame();
    let code = frame.code_block.clone();
    let registers = code.register_count as usize;
    let start = frame.rp as usize;
    let apart = context.vm.compiler_thread;
    let mut state = State { kinds: Vec::new(), stored: u64::MAX, plain: 0 };
    for (i, value) in context.vm.stack.stack[start..start + registers].iter().enumerate().take(64) {
        state.kinds.push(kind_of(value));
        if !is_counted(peek(value)) && kind_of(value) != Kind::Any {
            state.plain |= 1 << i;
        }
    }

    let jit = Jit::of(context)?;
    let compiled = jit.loops.entry(key).or_insert_with(|| Loop {
        _code: code.clone(),
        entry: None,
        job: None,
        kinds: Vec::new(),
        levels: Levels::default(),
        versions: 0,
        given_up: registers > 64,
        entered_at: 0,
        exits: 0,
        iterations: 0,
    });
    code.has_loops.set(true);
    compiled.versions += 1;
    if compiled.given_up || compiled.versions > VERSIONS {
        compiled.given_up = true;
        return None;
    }
    // A register that held different things each time has to be checked where it's used.
    for (i, (kind, before)) in state.kinds.iter_mut().zip(&compiled.kinds).enumerate() {
        if *before != Kind::Dead && kind != before {
            *kind = Kind::Any;
            state.plain &= !(1 << i);
        }
    }
    let levels = compiled.levels.clone();

    let described = Plan::new(&code, key.1, state.clone(), &levels, None).and_then(|plan| {
        let live = plan.blocks.get(&key.1)?.live;
        for (i, kind) in state.kinds.iter_mut().enumerate() {
            if live >> i & 1 == 0 {
                *kind = Kind::Dead;
            }
        }
        let owner = Owner::Loop(key.0, key.1);
        jit.describe(&code, key.1, &state, &plan, &levels, Frame::Loop, owner)
    });
    let written = match described {
        Some((context, exits)) if apart => jit.write_apart(key, context, exits),
        Some(described) => Err(described),
        None => {
            jit.loops.get_mut(&key)?.set_entry(None);
            return None;
        }
    };
    let (entry, job) = match written {
        Ok(job) => (None, Some(job)),
        Err((mut context, exits)) => {
            let is_written = helper::write(&mut context, &*jit.isa);
            (is_written.then(|| jit.install(&context, exits)).flatten(), None)
        }
    };
    let compiled = jit.loops.get_mut(&key)?;
    compiled.set_entry(entry);
    compiled.kinds = state.kinds;
    compiled.job = job;
    // It isn't known yet.
    compiled.given_up &= job.is_none();
    compiled.entry
}

/// Whether calling a function does nothing but run its code.
fn is_simple(code: &CodeBlock) -> bool {
    code.lazy.is_none()
        && code.handlers.is_empty()
        && code.register_count <= 64
        && !code.has_function_scope()
        && !code.has_binding_identifier()
        && !code.is_class_constructor()
        && !code.is_async()
        && !code.is_generator()
}

/// Compiles a function that was called often, if it's one that can be.
pub(crate) fn prepare(function: &JsObject, context: &mut Context) -> Option<Rc<Target>> {
    let ordinary = function.downcast_ref::<OrdinaryFunction>()?;
    if let Some(target) = compiled(&ordinary) {
        return Some(target);
    }
    let code = ordinary.code.clone();
    drop(ordinary);
    if !is_simple(&code) || code.parameter_length > 3 {
        return None;
    }
    let target = Rc::new(Target {
        entry: Cell::new(std::ptr::null()),
        arguments: code.parameter_length,
        function: function.clone(),
        environment: Cell::new(None),
        levels: RefCell::default(),
        exits: Cell::new(0),
        versions: Cell::new(1),
        given_up: Cell::new(false),
    });
    compile_function(&target, context)?;
    Jit::of(context)?.functions.push(Rc::clone(&target));
    code.compiled.replace(Rc::downgrade(&target));
    Some(target)
}

/// The machine code of a function, if it has any that fits its variables.
fn compiled(function: &OrdinaryFunction) -> Option<Rc<Target>> {
    let target = function.code.compiled.borrow().upgrade()?;
    let fits = target
        .environment
        .get()
        .is_none_or(|environment| environment == function.environments.address());
    (fits && !target.given_up.get()).then_some(target)
}

/// Writes the code of a function.
fn compile_function(target: &Target, context: &mut Context) -> Option<()> {
    let function = target.function.downcast_ref::<OrdinaryFunction>()?;
    let code = function.code.clone();
    let mut names = FxHashMap::default();
    let mut places = FxHashMap::default();
    let mut targets = FxHashMap::default();
    let mut last_argument = None;
    let mut pc = 0;
    while pc < code.bytecode.bytes.len() {
        let (instruction, next) = code.bytecode.next_instruction(pc);
        match instruction {
            Instruction::GetName { binding_index, .. } => {
                let locator = &code.bindings[u32::from(binding_index) as usize];
                let place = function.environments.place(locator)?;
                // SAFETY: The function keeps its environment alive.
                let value = unsafe { &*place };
                let object = value.as_object()?;
                if JsObject::equals(&object, &target.function) {
                    // SAFETY: The caller holds the target, which starts with the count of an `Rc`.
                    let itself = unsafe {
                        Rc::increment_strong_count(std::ptr::from_ref(target));
                        Rc::from_raw(std::ptr::from_ref(target))
                    };
                    targets.insert(peek(value), itself);
                } else {
                    let other = object.downcast_ref::<OrdinaryFunction>()?;
                    targets.insert(peek(value), compiled(&other)?);
                }
                names.insert(pc as u32, peek(value));
                places.insert(pc as u32, place.cast::<u64>());
            }
            Instruction::GetArgument { .. } => last_argument = Some(pc as u32),
            // These read arguments from the frame, which isn't there.
            Instruction::CreateMappedArgumentsObject { .. }
            | Instruction::CreateUnmappedArgumentsObject { .. }
            | Instruction::RestParameterInit { .. }
            | Instruction::CallEval { .. }
            | Instruction::CallEvalSpread { .. } => return None,
            _ => {}
        }
        pc = next;
    }
    let environment = (!names.is_empty()).then(|| function.environments.address());
    drop(function);

    let state = State {
        kinds: vec![Kind::Same(UNDEFINED); code.register_count as usize],
        stored: 0,
        plain: 0,
    };
    let levels = target.levels.borrow().clone();
    let plan = Plan::new(&code, 0, state.clone(), &levels, Some(&names))?;
    let frame = Frame::Function {
        arguments: target.arguments,
        last_argument,
        names: &names,
        places: &places,
        targets: &targets,
    };
    let owner = Owner::Function(std::ptr::from_ref(target));
    let jit = Jit::of(context)?;
    let (mut written, exits) = jit.describe(&code, 0, &state, &plan, &levels, frame, owner)?;
    if !helper::write(&mut written, &*jit.isa) {
        return None;
    }
    let entry = jit.install(&written, exits)?;
    target.entry.set(entry);
    target.environment.set(environment);
    Some(())
}

/// What a compiled function returned or threw.
fn returned(result: u64, context: &mut Context) -> JsResult<JsValue> {
    if result == THROWN {
        return Err(context
            .vm
            .pending_exception
            .take()
            .unwrap_or_else(|| RuntimeLimitError::Recursion.into()));
    }
    Ok(run::owned(result))
}

/// Calls a compiled function with the arguments on the stack, if it can be.
pub(crate) fn call(
    function: &JsObject,
    count: usize,
    context: &mut Context,
) -> Option<JsResult<JsValue>> {
    let direct = Direct::new(function, count, context, false)?;
    let stack = &context.vm.stack.stack;
    let start = stack.len() - count;
    if peek(&stack[start - 2]) != UNDEFINED {
        return None;
    }
    let mut arguments = [0; 3];
    for (argument, value) in arguments.iter_mut().zip(&stack[start..]) {
        *argument = peek(value);
        if is_counted(*argument) {
            return None;
        }
    }
    let result = direct.target.call(context, direct.rest, &arguments[..count]);
    context.vm.stack.stack.truncate(start - 2);
    Some(returned(result, context))
}

/// A compiled function that is about to be called a lot.
pub(crate) struct Direct {
    target: Rc<Target>,
    /// How many calls may nest.
    rest: u64,
}

impl Direct {
    /// `now` compiles the function if it isn't yet.
    pub(crate) fn new(
        function: &JsObject,
        count: usize,
        context: &mut Context,
        now: bool,
    ) -> Option<Self> {
        let target = {
            let function = function.downcast_ref::<OrdinaryFunction>()?;
            compiled(&function)
        };
        let target = match target {
            None if now => prepare(function, context)?,
            target => target?,
        };
        let depth = context.vm.frames.len() - 1 + context.vm.host_call_depth;
        let rest = context.vm.runtime_limits.recursion_limit().checked_sub(depth)?;
        (target.arguments as usize == count && rest > 0)
            .then_some(Self { target, rest: rest as u64 })
    }

    /// How the function orders two numbers. `None` means it has to be called normally.
    #[inline]
    pub(crate) fn compare(
        &self,
        a: &JsValue,
        b: &JsValue,
        context: &mut Context,
    ) -> Option<JsResult<Ordering>> {
        let (a, b) = (peek(a), peek(b));
        if !is_number(a) || !is_number(b) {
            return None;
        }
        let result = self.target.call(context, self.rest, &[a, b]);
        if result >> 32 == INT >> 32 {
            return Some(Ok((result as i32).cmp(&0)));
        }
        let order = returned(result, context).and_then(|order| order.to_number(context));
        Some(order.map(|order| order.partial_cmp(&0.0).unwrap_or(Ordering::Equal)))
    }
}

/// How a function that only subtracts its two arguments orders numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum NumericOrder {
    Ascending,
    Descending,
}

/// Recognizes `(a, b) => a - b` and `(a, b) => b - a`.
pub(crate) fn numeric_order(function: &JsObject) -> Option<NumericOrder> {
    #[derive(Clone, Copy)]
    enum Held {
        Argument(u32),
        Difference(u32, u32),
    }
    let function = function.downcast_ref::<OrdinaryFunction>()?;
    let code = &function.code;
    if !is_simple(code) || code.bytecode.bytes.len() > 200 {
        return None;
    }
    let mut registers = FxHashMap::default();
    let mut stack = Vec::new();
    let mut result = None;
    let mut pc = 0;
    while pc < code.bytecode.bytes.len() {
        let (instruction, next) = code.bytecode.next_instruction(pc);
        match instruction {
            Instruction::GetArgument { index, dst } => {
                registers.insert(u32::from(dst), Held::Argument(index.into()));
            }
            Instruction::Move { dst, src } => {
                registers.insert(u32::from(dst), *registers.get(&u32::from(src))?);
            }
            Instruction::Sub { dst, lhs, rhs } => {
                let (Held::Argument(lhs), Held::Argument(rhs)) =
                    (registers.get(&u32::from(lhs))?, registers.get(&u32::from(rhs))?)
                else {
                    return None;
                };
                registers.insert(u32::from(dst), Held::Difference(*lhs, *rhs));
            }
            Instruction::PushFromRegister { src } => stack.push(*registers.get(&u32::from(src))?),
            Instruction::PopIntoRegister { dst } => {
                registers.insert(u32::from(dst), stack.pop()?);
            }
            Instruction::SetAccumulator { src } => result = registers.get(&u32::from(src)).copied(),
            Instruction::CheckReturn => {}
            Instruction::Return => {
                return match result? {
                    Held::Difference(0, 1) => Some(NumericOrder::Ascending),
                    Held::Difference(1, 0) => Some(NumericOrder::Descending),
                    _ => None,
                };
            }
            _ => return None,
        }
        pc = next;
    }
    None
}

#[cfg(test)]
mod tests;

/// A function that only subtracts one property of one argument from the same property of the
/// other.
pub(crate) struct FieldOrder {
    /// The property.
    pub(crate) name: crate::JsString,
    /// Whether it subtracts the first argument's property from the second's.
    pub(crate) descending: bool,
}

/// Recognizes comparators like (a, b) => a.x - b.x and (a, b) => b.x - a.x.
pub(crate) fn field_order(function: &JsObject) -> Option<FieldOrder> {
    #[derive(Clone, Copy)]
    enum Held {
        Argument(u32),
        /// The property of an argument.
        Field(u32, usize),
        /// The difference of two properties, by the arguments they were read from.
        Difference(u32, u32),
    }
    let function = function.downcast_ref::<OrdinaryFunction>()?;
    let code = &function.code;
    if !is_simple(code) || code.bytecode.bytes.len() > 200 {
        return None;
    }
    let mut registers = FxHashMap::default();
    let mut stack = Vec::new();
    let mut result = None;
    let mut pc = 0;
    while pc < code.bytecode.bytes.len() {
        let (instruction, next) = code.bytecode.next_instruction(pc);
        match instruction {
            Instruction::GetArgument { index, dst } => {
                registers.insert(u32::from(dst), Held::Argument(index.into()));
            }
            Instruction::Move { dst, src } => {
                registers.insert(u32::from(dst), *registers.get(&u32::from(src))?);
            }
            Instruction::GetPropertyByName {
                dst,
                value,
                ic_index,
            } => {
                let Held::Argument(argument) = registers.get(&u32::from(value))? else {
                    return None;
                };
                registers.insert(
                    u32::from(dst),
                    Held::Field(*argument, usize::from(ic_index)),
                );
            }
            Instruction::Sub { dst, lhs, rhs } => {
                let (Held::Field(lhs, lhs_name), Held::Field(rhs, rhs_name)) = (
                    registers.get(&u32::from(lhs))?,
                    registers.get(&u32::from(rhs))?,
                ) else {
                    return None;
                };
                if code.ic[*lhs_name].name != code.ic[*rhs_name].name {
                    return None;
                }
                registers.insert(u32::from(dst), Held::Difference(*lhs, *rhs));
            }
            Instruction::PushFromRegister { src } => stack.push(*registers.get(&u32::from(src))?),
            Instruction::PopIntoRegister { dst } => {
                registers.insert(u32::from(dst), stack.pop()?);
            }
            Instruction::SetAccumulator { src } => result = registers.get(&u32::from(src)).copied(),
            Instruction::CheckReturn => {}
            Instruction::Return => {
                let descending = match result? {
                    Held::Difference(0, 1) => false,
                    Held::Difference(1, 0) => true,
                    _ => return None,
                };
                let name = code.ic.first()?.name.clone();
                return Some(FieldOrder { name, descending });
            }
            _ => return None,
        }
        pc = next;
    }
    None
}
