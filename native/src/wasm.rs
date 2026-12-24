//! Runs WebAssembly with Wasmtime. `web/wasm.js` turns this into the `WebAssembly` that pages see.

use boa_engine::builtins::array_buffer::AlignedVec;
use boa_engine::object::builtins::{JsArray, JsArrayBuffer, JsFunction, JsUint8Array};
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::{
    Context, JsArgs, JsBigInt, JsData, JsError, JsNativeError, JsResult, JsString, JsValue,
    NativeFunction, Source, js_string,
};
use boa_gc::{Finalize, Trace};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use wasmtime::{
    AsContext, AsContextMut, Config, Engine, Extern, ExternRef, ExternType, Func, FuncType, Global,
    GlobalType, HeapType, Instance, Memory, MemoryType, Module, Mutability, Ref, RootScope, Store,
    StoreContextMut, Table, TableType, Trap, Val, ValType,
};

/// Everything the WebAssembly of one page made. It stays until the page closes.
struct Machine {
    store: RefCell<Store<()>>,
    /// The store while WebAssembly runs and calls a script.
    running: Cell<Option<*mut StoreContextMut<'static, ()>>>,
    /// What a script threw while WebAssembly waited for it.
    thrown: RefCell<Option<JsError>>,
    modules: RefCell<Vec<(Module, Rc<[u32]>)>>,
    memories: RefCell<Vec<Shown>>,
    tables: RefCell<Vec<Table>>,
    globals: RefCell<Vec<Global>>,
    functions: RefCell<Functions>,
}

/// A memory, and the buffer through which scripts see it.
struct Shown {
    memory: Memory,
    buffer: Option<(JsArrayBuffer, usize)>,
}

/// Scripts have to get the same object every time for the same function.
#[derive(Default)]
struct Functions {
    objects: HashMap<usize, JsObject>,
    /// By the address of the object.
    functions: HashMap<usize, Func>,
}

#[derive(Trace, Finalize, JsData)]
struct Holder(#[unsafe_ignore_trace] Rc<Machine>);

#[derive(Trace, Finalize, Clone)]
struct Held<T: 'static>(#[unsafe_ignore_trace] T);

/// Wasmtime wants what it holds to be usable from every thread.
struct OneThread<T>(T);

// SAFETY: A page and its store never leave their thread.
unsafe impl<T> Send for OneThread<T> {}
// SAFETY: As above.
unsafe impl<T> Sync for OneThread<T> {}

/// A value on its way in or out.
enum Plain {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Func(Option<Func>),
    Extern(Option<JsValue>),
}

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = Config::new();
        config.wasm_backtrace_max_frames(None);
        Engine::new(&config).expect("the settings fit this computer")
    })
}

fn failed(error: impl std::fmt::Display) -> JsError {
    JsNativeError::error()
        .with_message(format!("{error:#}"))
        .into()
}

fn wrong(message: &'static str) -> JsError {
    JsNativeError::typ().with_message(message).into()
}

impl Machine {
    fn of(context: &mut Context) -> Rc<Self> {
        if let Some(holder) = context.get_data::<Holder>() {
            return Rc::clone(&holder.0);
        }
        let machine = Rc::new(Self {
            store: RefCell::new(Store::new(engine(), ())),
            running: Cell::new(None),
            thrown: RefCell::default(),
            modules: RefCell::default(),
            memories: RefCell::default(),
            tables: RefCell::default(),
            globals: RefCell::default(),
            functions: RefCell::default(),
        });
        context.insert_data(Holder(Rc::clone(&machine)));
        machine
    }

    fn with<T>(&self, work: impl FnOnce(StoreContextMut<'_, ()>) -> T) -> T {
        match self.running.get() {
            // SAFETY: It points to the store of the call that waits for this script, which
            // nothing else uses until the script is done.
            Some(store) => work(unsafe { &mut *store }.as_context_mut()),
            None => work(self.store.borrow_mut().as_context_mut()),
        }
    }

    /// Like `with`, for work that may call scripts.
    fn run<T>(&self, context: &mut Context, work: impl FnOnce(StoreContextMut<'_, ()>) -> T) -> T {
        let before = CONTEXT.replace(context);
        let result = self.with(work);
        CONTEXT.set(before);
        result
    }

    /// Takes buffers away from scripts when their memory has grown, as pages expect.
    fn check_memories(&self) -> JsResult<()> {
        let count = self.memories.borrow().len();
        for index in 0..count {
            let memory = self.memories.borrow()[index].memory;
            let size = self.with(|store| memory.data_size(&store));
            let mut memories = self.memories.borrow_mut();
            let shown = &mut memories[index].buffer;
            if shown.as_ref().is_some_and(|(_, shown)| *shown != size) {
                let (buffer, _) = shown.take().expect("just seen");
                drop(memories);
                // This vector doesn't own the memory, so dropping it does nothing.
                drop(buffer.detach(&lock())?);
            }
        }
        Ok(())
    }

    fn function_object(
        self: &Rc<Self>,
        function: Func,
        number: Option<u32>,
        context: &mut Context,
    ) -> JsObject {
        let (address, kind) =
            self.with(|mut store| (function.to_raw(&mut store).addr(), function.ty(&store)));
        if let Some(object) = self.functions.borrow().objects.get(&address) {
            return object.clone();
        }
        let call =
            |_: &JsValue, arguments: &[JsValue], held: &Held<Func>, context: &mut Context| {
                Machine::of(context).call(held.0, arguments, context)
            };
        let call = NativeFunction::from_copy_closure_with_captures(call, Held(function));
        let name = number.map_or_else(String::new, |number| number.to_string());
        let object: JsObject = FunctionObjectBuilder::new(context.realm(), call)
            .name(JsString::from(name))
            .length(kind.params().len())
            .build()
            .into();
        let mut functions = self.functions.borrow_mut();
        functions.functions.insert(address_of(&object), function);
        functions.objects.insert(address, object.clone());
        object
    }

    fn call(
        self: &Rc<Self>,
        function: Func,
        arguments: &[JsValue],
        context: &mut Context,
    ) -> JsResult<JsValue> {
        let kind = self.with(|store| function.ty(&store));
        let arguments = kind
            .params()
            .enumerate()
            .map(|(i, kind)| self.read(arguments.get_or_undefined(i), &kind, context))
            .collect::<JsResult<Vec<_>>>()?;
        let called = self.run(context, |store| {
            let mut scope = RootScope::new(store);
            let arguments = arguments
                .into_iter()
                .map(|value| value.give(&mut scope))
                .collect::<wasmtime::Result<Vec<_>>>()?;
            let mut results = vec![Val::I32(0); kind.results().len()];
            function.call(&mut scope, &arguments, &mut results)?;
            results
                .into_iter()
                .map(|value| Plain::take(value, &mut scope))
                .collect::<wasmtime::Result<Vec<_>>>()
        });
        self.check_memories()?;
        match called {
            Ok(results) => self.show_all(results, context),
            Err(error) => Err(self.thrown.take().unwrap_or_else(|| {
                let trap = error.downcast_ref::<Trap>().map(ToString::to_string);
                let message = trap.unwrap_or_else(|| format!("{error:#}"));
                let message = message.trim_start_matches("wasm trap: ").to_owned();
                // `web/wasm.js` turns this into a `RuntimeError`.
                let error = JsNativeError::error().with_message(message);
                match runtime_error(context) {
                    Some(make) => make
                        .call(
                            &JsValue::undefined(),
                            &[error.into_opaque(context).into()],
                            context,
                        )
                        .map_or_else(|error| error, JsError::from_opaque),
                    None => error.into(),
                }
            })),
        }
    }

    /// Makes a script function callable from WebAssembly.
    fn import(self: &Rc<Self>, script: JsObject, kind: FuncType) -> Func {
        let held = OneThread((Rc::downgrade(self), script));
        let results_of = kind.clone();
        self.with(|store| {
            Func::new(store, kind, move |mut caller, arguments, results| {
                let held = &held;
                let (machine, script) = &held.0;
                let machine = machine.upgrade().expect("it owns the running store");
                let mut plain = Vec::with_capacity(arguments.len());
                for value in arguments {
                    plain.push(Plain::take(*value, &mut caller)?);
                }
                let mut store = caller.as_context_mut();
                let before = machine.running.replace(Some(
                    (&raw mut store).cast::<StoreContextMut<'static, ()>>(),
                ));
                // SAFETY: WebAssembly only runs while `run` holds on to the context.
                let context = unsafe { &mut *CONTEXT.get() };
                let answer = machine.run_script(script, plain, &results_of, context);
                machine.running.set(before);
                match answer {
                    Ok(answers) => {
                        for (result, answer) in results.iter_mut().zip(answers) {
                            *result = answer.give(&mut caller)?;
                        }
                        Ok(())
                    }
                    Err(error) => {
                        *machine.thrown.borrow_mut() = Some(error);
                        Err(wasmtime::Error::msg("a script failed"))
                    }
                }
            })
        })
    }

    fn run_script(
        self: &Rc<Self>,
        script: &JsObject,
        arguments: Vec<Plain>,
        kind: &FuncType,
        context: &mut Context,
    ) -> JsResult<Vec<Plain>> {
        self.check_memories()?;
        let arguments = arguments
            .into_iter()
            .map(|value| self.show(value, context))
            .collect::<JsResult<Vec<_>>>()?;
        let answer = script.call(&JsValue::undefined(), &arguments, context)?;
        let kinds: Vec<_> = kind.results().collect();
        match &*kinds {
            [] => Ok(Vec::new()),
            [kind] => Ok(vec![self.read(&answer, kind, context)?]),
            kinds => {
                let answers = answer
                    .as_object()
                    .ok_or_else(|| wrong("the function has to return several values"))?;
                (0..)
                    .zip(kinds)
                    .map(|(i, kind): (u32, _)| {
                        let answer = answers.get(i, context)?;
                        self.read(&answer, kind, context)
                    })
                    .collect()
            }
        }
    }

    /// Reads a value from a script.
    fn read(
        self: &Rc<Self>,
        value: &JsValue,
        kind: &ValType,
        context: &mut Context,
    ) -> JsResult<Plain> {
        Ok(match kind {
            ValType::I32 => Plain::I32(value.to_i32(context)?),
            ValType::I64 => Plain::I64(value.to_big_int64(context)?),
            ValType::F32 => Plain::F32(value.to_number(context)? as f32),
            ValType::F64 => Plain::F64(value.to_number(context)?),
            ValType::Ref(kind) if kind.heap_type().is_extern() => {
                Plain::Extern((!value.is_null()).then(|| value.clone()))
            }
            ValType::Ref(_) if value.is_null() => Plain::Func(None),
            ValType::Ref(_) => {
                let functions = self.functions.borrow();
                let function = value
                    .as_object()
                    .and_then(|object| functions.functions.get(&address_of(&object)).copied());
                Plain::Func(Some(function.ok_or_else(|| {
                    wrong("only functions from WebAssembly and null can go here")
                })?))
            }
            ValType::V128 => return Err(wrong("scripts can't use this kind of number")),
        })
    }

    fn show(self: &Rc<Self>, value: Plain, context: &mut Context) -> JsResult<JsValue> {
        Ok(match value {
            Plain::I32(value) => value.into(),
            Plain::I64(value) => JsBigInt::from(value).into(),
            Plain::F32(value) => f64::from(value).into(),
            Plain::F64(value) => value.into(),
            Plain::Extern(value) => value.unwrap_or(JsValue::null()),
            Plain::Func(None) => JsValue::null(),
            Plain::Func(Some(function)) => self.function_object(function, None, context).into(),
        })
    }

    fn show_all(
        self: &Rc<Self>,
        mut values: Vec<Plain>,
        context: &mut Context,
    ) -> JsResult<JsValue> {
        match values.len() {
            0 => Ok(JsValue::undefined()),
            1 => self.show(values.remove(0), context),
            _ => {
                let values = values
                    .into_iter()
                    .map(|value| self.show(value, context))
                    .collect::<JsResult<Vec<_>>>()?;
                Ok(JsArray::from_iter(values, context).into())
            }
        }
    }
}

impl Plain {
    fn give(self, store: &mut impl AsContextMut<Data = ()>) -> wasmtime::Result<Val> {
        Ok(match self {
            Self::I32(value) => Val::I32(value),
            Self::I64(value) => Val::I64(value),
            Self::F32(value) => Val::F32(value.to_bits()),
            Self::F64(value) => Val::F64(value.to_bits()),
            Self::Func(function) => Val::FuncRef(function),
            Self::Extern(None) => Val::ExternRef(None),
            Self::Extern(Some(value)) => {
                Val::ExternRef(Some(ExternRef::new(store, OneThread(value))?))
            }
        })
    }

    fn take(value: Val, store: &mut impl AsContextMut<Data = ()>) -> wasmtime::Result<Self> {
        Ok(match value {
            Val::I32(value) => Self::I32(value),
            Val::I64(value) => Self::I64(value),
            Val::F32(value) => Self::F32(f32::from_bits(value)),
            Val::F64(value) => Self::F64(f64::from_bits(value)),
            Val::FuncRef(function) => Self::Func(function),
            Val::ExternRef(None) => Self::Extern(None),
            Val::ExternRef(Some(value)) => {
                let held = value.data(store.as_context())?;
                let held = held.and_then(|held| held.downcast_ref::<OneThread<JsValue>>());
                Self::Extern(held.map(|held| held.0.clone()))
            }
            _ => return Err(wasmtime::Error::msg("scripts can't use this kind of value")),
        })
    }
}

thread_local!(static CONTEXT: Cell<*mut Context> = const { Cell::new(std::ptr::null_mut()) });

fn address_of(object: &JsObject) -> usize {
    std::ptr::from_ref(object.as_ref()).addr()
}

const RUNTIME_ERROR: JsString = js_string!("runtimeError");

/// What `web/wasm.js` gave to make errors with.
fn runtime_error(context: &mut Context) -> Option<JsObject> {
    let tools = context.get_data::<Tools>()?.0.clone();
    tools.get(RUNTIME_ERROR, context).ok()?.as_object()
}

#[derive(Trace, Finalize, JsData)]
struct Tools(JsObject);

type Work = fn(&Rc<Machine>, &[JsValue], &mut Context) -> JsResult<JsValue>;

const WASM_SCRIPT: &str = concat!(
    "(function(tools, add) { \"use strict\";\n",
    include_str!("web/wasm.js"),
    "\n})",
);

/// Adds a lazy loader for `web/wasm.js` and its Wasmtime backing functions.
pub fn add_to(tools: &JsObject, context: &mut Context) -> JsResult<()> {
    let loader = NativeFunction::from_copy_closure(|_, _, context| build_wasm_tools(context));
    let loader = FunctionObjectBuilder::new(context.realm(), loader)
        .name(js_string!("wasm"))
        .build();
    tools.set(js_string!("wasm"), loader, true, context)?;
    Ok(())
}

fn build_wasm_tools(context: &mut Context) -> JsResult<JsValue> {
    const ALL: [(&str, Work); 15] = [
        ("validate", |_, arguments, context| {
            Ok(Module::validate(engine(), &bytes(arguments, context)?)
                .is_ok()
                .into())
        }),
        ("compile", compile),
        ("describe", describe),
        ("instantiate", instantiate),
        ("memory", |machine, arguments, context| {
            let (least, most) = limits(arguments, 0, context)?;
            let kind = MemoryType::new(least, most).map_err(failed)?;
            let memory = machine
                .with(|store| Memory::new(store, kind))
                .map_err(failed)?;
            Ok(machine.add_memory(memory))
        }),
        ("buffer", buffer),
        ("growMemory", |machine, arguments, context| {
            let memory = machine.memories.borrow()[index(arguments, context)?].memory;
            let more = arguments.get_or_undefined(1).to_u32(context)?;
            let before = machine
                .with(|store| memory.grow(store, more.into()))
                .map_err(failed)?;
            machine.check_memories()?;
            Ok((before as f64).into())
        }),
        ("table", |machine, arguments, context| {
            let (least, most) = limits(arguments, 1, context)?;
            let kind = value_type(arguments.get_or_undefined(0), context)?;
            let ValType::Ref(of) = kind.clone() else {
                return Err(wrong("not a table type"));
            };
            let first = machine.read(arguments.get_or_undefined(3), &kind, context)?;
            let table = machine.with(|mut store| {
                let first = reference(first, &mut store)?;
                Table::new(store, TableType::new(of, least, most)?, first)
            });
            machine.tables.borrow_mut().push(table.map_err(failed)?);
            Ok((machine.tables.borrow().len() as u32 - 1).into())
        }),
        ("tableSize", |machine, arguments, context| {
            let table = machine.tables.borrow()[index(arguments, context)?];
            Ok((machine.with(|store| table.size(&store)) as f64).into())
        }),
        ("tableGet", |machine, arguments, context| {
            let table = machine.tables.borrow()[index(arguments, context)?];
            let at = arguments.get_or_undefined(1).to_u32(context)?;
            let value = machine.with(|store| {
                let mut scope = RootScope::new(store);
                let value = table.get(&mut scope, at.into()).map(Val::from);
                value.map(|value| Plain::take(value, &mut scope))
            });
            let value = value.ok_or_else(outside)?.map_err(failed)?;
            machine.show(value, context)
        }),
        ("tableSet", |machine, arguments, context| {
            let table = machine.tables.borrow()[index(arguments, context)?];
            let at = arguments.get_or_undefined(1).to_u32(context)?;
            let kind = machine.with(|store| ValType::Ref(table.ty(&store).element().clone()));
            let value = machine.read(arguments.get_or_undefined(2), &kind, context)?;
            machine
                .with(|mut store| {
                    let value = reference(value, &mut store)?;
                    table.set(store, at.into(), value)
                })
                .map_err(|_| outside())?;
            Ok(JsValue::undefined())
        }),
        ("growTable", |machine, arguments, context| {
            let table = machine.tables.borrow()[index(arguments, context)?];
            let more = arguments.get_or_undefined(1).to_u32(context)?;
            let kind = machine.with(|store| ValType::Ref(table.ty(&store).element().clone()));
            let value = machine.read(arguments.get_or_undefined(2), &kind, context)?;
            let before = machine.with(|mut store| {
                let value = reference(value, &mut store)?;
                table.grow(store, more.into(), value)
            });
            Ok((before.map_err(|_| outside())? as f64).into())
        }),
        ("global", |machine, arguments, context| {
            let kind = value_type(arguments.get_or_undefined(0), context)?;
            let mutable = if arguments.get_or_undefined(1).to_boolean() {
                Mutability::Var
            } else {
                Mutability::Const
            };
            let value = machine.read(arguments.get_or_undefined(2), &kind, context)?;
            let global = machine.with(|mut store| {
                let value = value.give(&mut store)?;
                Global::new(store, GlobalType::new(kind, mutable), value)
            });
            machine.globals.borrow_mut().push(global.map_err(failed)?);
            Ok((machine.globals.borrow().len() as u32 - 1).into())
        }),
        ("globalGet", |machine, arguments, context| {
            let global = machine.globals.borrow()[index(arguments, context)?];
            let value = machine.with(|store| {
                let mut scope = RootScope::new(store);
                let value = global.get(&mut scope);
                Plain::take(value, &mut scope)
            });
            machine.show(value.map_err(failed)?, context)
        }),
        ("globalSet", |machine, arguments, context| {
            let global = machine.globals.borrow()[index(arguments, context)?];
            let kind = machine.with(|store| global.ty(&store).content().clone());
            let value = machine.read(arguments.get_or_undefined(1), &kind, context)?;
            machine
                .with(|mut store| {
                    let value = value.give(&mut store)?;
                    global.set(store, value)
                })
                .map_err(|_| wrong("this global can't change"))?;
            Ok(JsValue::undefined())
        }),
    ];
    let wasm_tools = JsObject::with_null_proto();
    for (name, work) in ALL {
        let function = move |_: &JsValue, arguments: &[JsValue], context: &mut Context| {
            work(&Machine::of(context), arguments, context)
        };
        let function = NativeFunction::from_copy_closure(function);
        let function = FunctionObjectBuilder::new(context.realm(), function).build();
        wasm_tools.set(JsString::from(name), function, true, context)?;
    }
    context.insert_data(Tools(wasm_tools.clone()));
    let script = context.eval(Source::from_bytes(WASM_SCRIPT))?;
    wasm_tools.set(js_string!("script"), script, true, context)?;
    Ok(wasm_tools.into())
}

fn outside() -> JsError {
    JsNativeError::range()
        .with_message("outside of the table")
        .into()
}

fn index(arguments: &[JsValue], context: &mut Context) -> JsResult<usize> {
    Ok(arguments.get_or_undefined(0).to_u32(context)? as usize)
}

fn limits(arguments: &[JsValue], at: usize, context: &mut Context) -> JsResult<(u32, Option<u32>)> {
    let least = arguments.get_or_undefined(at).to_u32(context)?;
    let most = arguments.get_or_undefined(at + 1);
    let most = if most.is_undefined() {
        None
    } else {
        Some(most.to_u32(context)?)
    };
    Ok((least, most))
}

fn reference(value: Plain, store: &mut StoreContextMut<'_, ()>) -> wasmtime::Result<Ref> {
    let value = value.give(store)?;
    value
        .ref_()
        .ok_or_else(|| wasmtime::Error::msg("not a reference"))
}

fn value_type(name: &JsValue, context: &mut Context) -> JsResult<ValType> {
    Ok(match &*name.to_string(context)?.to_std_string_lossy() {
        "i32" => ValType::I32,
        "i64" => ValType::I64,
        "f32" => ValType::F32,
        "f64" => ValType::F64,
        "externref" => ValType::EXTERNREF,
        "anyfunc" | "funcref" => ValType::FUNCREF,
        _ => return Err(wrong("not a WebAssembly type")),
    })
}

fn name_of(kind: &ValType) -> &'static str {
    match kind {
        ValType::I32 => "i32",
        ValType::I64 => "i64",
        ValType::F32 => "f32",
        ValType::F64 => "f64",
        ValType::V128 => "v128",
        ValType::Ref(kind) if matches!(kind.heap_type(), HeapType::Extern) => "externref",
        ValType::Ref(_) => "anyfunc",
    }
}

fn bytes(arguments: &[JsValue], context: &mut Context) -> JsResult<Vec<u8>> {
    let object = arguments
        .get_or_undefined(0)
        .as_object()
        .ok_or_else(|| wrong("not bytes"))?;
    let array = JsUint8Array::from_object(object)?;
    let (start, length) = (array.byte_offset(context)?, array.byte_length(context)?);
    let buffer = array
        .buffer(context)?
        .as_object()
        .ok_or_else(|| wrong("not bytes"))?;
    let buffer = JsArrayBuffer::from_object(buffer)?;
    let data = buffer.data().ok_or_else(|| wrong("the buffer is gone"))?;
    Ok(data[start..start + length].to_vec())
}

/// The numbers that a module gives to what it exports, in the order of its exports. Functions are
/// called after them.
fn export_numbers(module: &[u8]) -> Option<Vec<u32>> {
    fn number(bytes: &mut &[u8]) -> Option<u32> {
        let mut number = 0;
        for shift in (0..32).step_by(7) {
            let (&byte, rest) = bytes.split_first()?;
            *bytes = rest;
            number |= u32::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(number);
            }
        }
        None
    }
    const EXPORTS: u8 = 7;
    let mut rest = module.get(8..)?;
    while let Some((&kind, after)) = rest.split_first() {
        rest = after;
        let length = number(&mut rest)? as usize;
        let mut section = rest.get(..length)?;
        rest = &rest[length..];
        if kind == EXPORTS {
            let count = number(&mut section)?;
            return (0..count)
                .map(|_| {
                    let name = number(&mut section)? as usize;
                    // After the name comes a byte for the kind.
                    section = section.get(name + 1..)?;
                    number(&mut section)
                })
                .collect();
        }
    }
    Some(Vec::new())
}

fn compile(
    machine: &Rc<Machine>,
    arguments: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let bytes = bytes(arguments, context)?;
    let module = Module::from_binary(engine(), &bytes).map_err(failed)?;
    let numbers = export_numbers(&bytes).unwrap_or_default().into();
    machine.modules.borrow_mut().push((module, numbers));
    Ok((machine.modules.borrow().len() as u32 - 1).into())
}

fn kind_of(kind: &ExternType) -> &'static str {
    match kind {
        ExternType::Func(_) => "function",
        ExternType::Global(_) => "global",
        ExternType::Table(_) => "table",
        ExternType::Memory(_) => "memory",
        ExternType::Tag(_) => "tag",
    }
}

fn describe(
    machine: &Rc<Machine>,
    arguments: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let (module, _) = machine.modules.borrow()[index(arguments, context)?].clone();
    let imports: Vec<_> = module
        .imports()
        .map(|import| {
            let of = match import.ty() {
                ExternType::Global(kind) => name_of(kind.content()),
                _ => "",
            };
            json!({ "module": import.module(), "name": import.name(), "kind": kind_of(&import.ty()), "of": of })
        })
        .collect();
    let exports: Vec<_> = module
        .exports()
        .map(|export| json!({ "name": export.name(), "kind": kind_of(&export.ty()) }))
        .collect();
    JsValue::from_json(&json!({ "imports": imports, "exports": exports }), context)
}

/// Takes the number of a module and what it imports: functions, or the numbers of other things.
/// Returns what it exports in the same way.
fn instantiate(
    machine: &Rc<Machine>,
    arguments: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let (module, numbers) = machine.modules.borrow()[index(arguments, context)?].clone();
    let given = arguments
        .get_or_undefined(1)
        .as_object()
        .ok_or_else(|| wrong("no imports"))?;
    let mut imports = Vec::new();
    for (i, import) in module.imports().enumerate() {
        let given = given.get(i as u32, context)?;
        let number = given.as_number().unwrap_or(0.0) as usize;
        imports.push(match import.ty() {
            ExternType::Func(kind) => {
                let script = given.as_object().and_then(JsFunction::from_object);
                let script: JsObject = script.ok_or_else(|| wrong("not a function"))?.into();
                let known = machine
                    .functions
                    .borrow()
                    .functions
                    .get(&address_of(&script))
                    .copied();
                known.unwrap_or_else(|| machine.import(script, kind)).into()
            }
            ExternType::Global(_) => Extern::Global(machine.globals.borrow()[number]),
            ExternType::Table(_) => Extern::Table(machine.tables.borrow()[number]),
            ExternType::Memory(_) => Extern::Memory(machine.memories.borrow()[number].memory),
            ExternType::Tag(_) => return Err(wrong("exceptions can't be imported yet")),
        });
    }
    let made = machine.run(context, |store| Instance::new(store, &module, &imports));
    machine.check_memories()?;
    let instance = made.map_err(|error| machine.thrown.take().unwrap_or_else(|| failed(error)))?;
    let exports: Vec<Extern> = machine.with(|mut store| {
        let names: Vec<_> = module
            .exports()
            .map(|export| export.name().to_owned())
            .collect();
        names
            .iter()
            .filter_map(|name| instance.get_export(&mut store, name))
            .collect()
    });
    let mut shown = Vec::with_capacity(exports.len());
    for (place, export) in exports.into_iter().enumerate() {
        shown.push(match export {
            Extern::Func(function) => machine
                .function_object(function, numbers.get(place).copied(), context)
                .into(),
            Extern::Global(global) => machine.number_of(&machine.globals, global, same_global),
            Extern::Table(table) => machine.number_of(&machine.tables, table, same_table),
            Extern::Memory(memory) => {
                let known = machine.memories.borrow().iter().position(|shown| {
                    machine.with(|store| shown.memory.data_ptr(&store) == memory.data_ptr(&store))
                });
                match known {
                    Some(number) => (number as u32).into(),
                    None => machine.add_memory(memory),
                }
            }
            _ => JsValue::null(),
        });
    }
    Ok(JsArray::from_iter(shown, context).into())
}

// Wasmtime has no way to compare these, but the same thing always has the same debug text.
fn same_global(a: &Global, b: &Global) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

fn same_table(a: &Table, b: &Table) -> bool {
    format!("{a:?}") == format!("{b:?}")
}

impl Machine {
    fn add_memory(&self, memory: Memory) -> JsValue {
        let mut memories = self.memories.borrow_mut();
        memories.push(Shown {
            memory,
            buffer: None,
        });
        (memories.len() as u32 - 1).into()
    }

    fn number_of<T>(&self, all: &RefCell<Vec<T>>, one: T, same: fn(&T, &T) -> bool) -> JsValue {
        let mut all = all.borrow_mut();
        let number = all
            .iter()
            .position(|other| same(other, &one))
            .unwrap_or(all.len());
        if number == all.len() {
            all.push(one);
        }
        (number as u32).into()
    }
}

/// The key that detaches the buffers of memories.
fn lock() -> JsValue {
    js_string!("WebAssembly.Memory").into()
}

fn buffer(
    machine: &Rc<Machine>,
    arguments: &[JsValue],
    context: &mut Context,
) -> JsResult<JsValue> {
    let number = index(arguments, context)?;
    machine.check_memories()?;
    if let Some((buffer, _)) = &machine.memories.borrow()[number].buffer {
        return Ok(buffer.clone().into());
    }
    let memory = machine.memories.borrow()[number].memory;
    let (data, size) = machine.with(|store| (memory.data_ptr(&store), memory.data_size(&store)));
    // SAFETY: The memory is at least this large and page aligned. It stays in place until it
    // grows or the page closes, and `check_memories` takes the buffer away when it grows. A
    // vector with a capacity of 0 never frees or resizes it.
    let block = unsafe { AlignedVec::from_raw_parts(data, 64, size, 0) };
    let buffer = JsArrayBuffer::from_byte_block(block, context)?;
    // A script that moves the buffer would keep it after the memory has gone.
    buffer.lock(lock());
    machine.memories.borrow_mut()[number].buffer = Some((buffer.clone(), size));
    Ok(buffer.into())
}
