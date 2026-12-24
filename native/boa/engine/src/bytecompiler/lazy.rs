//! Functions that are compiled when they are first called.
//!
//! Most functions of a large page never run. On a GitHub page, 20,000 of 24,000 never do, and
//! their code would take about 30 MB. A function that can wait gets a [`CodeBlock`] without code,
//! which only knows where its text is. Its first call parses that text again, analyzes it inside
//! the scopes it was found in, and compiles it. The same text in the same scopes gives the same
//! code, which `CRUST_LAZY_CHECK=1` confirms for every function by compiling it both ways.

use super::{ByteCompiler, FunctionCompiler, FunctionSpec, NodeKind};
use crate::{
    Context, JsNativeError, JsResult, JsString, Script, SpannedSourceText,
    builtins::function::{OrdinaryFunction, ThisMode},
    object::JsObject,
    optimizer::{Optimizer, OptimizerOptions},
    script::ParsedScript,
    vm::{
        CodeBlock, CodeBlockFlags, Constant,
        opcode::{InstructionIterator, Opcode},
        source_info::SourcePath,
    },
};
use boa_ast::{
    Expression,
    lazy::stands_alone,
    scope::Scope,
    scope_analyzer::{analyze_lazy_function, analyze_lazy_method},
    visitor::VisitWith,
};
use boa_gc::{Finalize, Gc, GcRefCell, Trace};
use boa_parser::{Parser, Source};
use std::cell::Cell;

/// What a function needs to be compiled later, as it would have been compiled with its script.
#[derive(Debug)]
pub(crate) struct LazyFunction {
    /// The scope the function was found in.
    parent: Scope,
    variable_scope: Scope,
    lexical_scope: Scope,
    /// Whether the function has a name binding of its own, like a named function expression.
    binding_identifier: bool,
    /// Whether the code around the function is strict, which the parser needs.
    strict: bool,
    /// Whether `yield` and `await` are expressions around the function.
    allow_yield: bool,
    allow_await: bool,
    source_path: SourcePath,
    /// How its script was analyzed and optimized.
    origin: Origin,
    /// Whether it is the method of an object literal or a class.
    method: bool,
}

/// What kind of function is to wait.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Later {
    /// A function, found as an expression or a declaration.
    Function(NodeKind),
    /// The method of an object literal or a class, which is strict or not like the code around it.
    Method {
        strict: bool,
        origin: Option<Origin>,
    },
}

/// How the scope analysis and the optimizer went through the script a function is in, which a
/// function compiled later goes through again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Origin {
    /// The strictness the scope analysis gave functions: that of the script, or the function's
    /// own `"use strict"`, but not that of the functions around it.
    pub(crate) strict: bool,
    /// Whether the script is a module, where `import.meta` is allowed and `await` is reserved.
    pub(crate) module: bool,
    pub(crate) optimized: Optimized,
}

impl Origin {
    /// The origin of a function inside.
    pub(crate) const fn inner(self, kind: NodeKind) -> Self {
        Self {
            strict: self.strict,
            module: self.module,
            optimized: self.optimized.inner(kind),
        }
    }
}

/// What the optimizer of a script did to a part of it. It folds the constants of every expression
/// it reaches, and takes dead code out of the statements it reaches on its way, but it does not go
/// on to the statements of functions inside expressions. A function compiled later goes through
/// the same, so that its code is the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Optimized {
    /// Not optimized, like modules, `eval` and the `Function` constructor.
    No,
    /// Its expressions were optimized with these options.
    Expressions(OptimizerOptions),
    /// Its statements were too.
    Statements(OptimizerOptions),
}

impl Optimized {
    /// What the optimizer did to a function inside: a declaration is reached as a statement.
    pub(crate) const fn inner(self, kind: NodeKind) -> Self {
        match (self, kind) {
            (Self::Statements(options), NodeKind::Expression) => Self::Expressions(options),
            (optimized, _) => optimized,
        }
    }
}

/// A function that waits for its first call, and its code once it was called.
#[derive(Debug, Trace, Finalize)]
pub(crate) struct Lazy {
    #[unsafe_ignore_trace]
    function: LazyFunction,
    compiled: GcRefCell<Option<Gc<CodeBlock>>>,
    /// The code compiled with the script, to compare with, when checking.
    eager: Option<Gc<CodeBlock>>,
}

thread_local! {
    /// Compile every function both ways and compare, for testing.
    static CHECK: bool = std::env::var_os("CRUST_LAZY_CHECK").is_some();
    /// Show the code of the first functions that differ.
    static SHOW: bool = std::env::var("CRUST_LAZY_CHECK").is_ok_and(|value| value == "2");
    /// Functions checked, and how many of them came out different.
    static CHECKED: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// Whether functions are compiled both ways, which takes all of their code.
pub(crate) fn checks_lazy_functions() -> bool {
    CHECK.with(|check| *check)
}

impl ByteCompiler<'_> {
    /// Makes a function wait for its first call to be compiled, if it can.
    pub(super) fn compile_later(
        &mut self,
        function: &FunctionSpec<'_>,
        name: &JsString,
        later: Later,
    ) -> Option<Gc<CodeBlock>> {
        let span = function.linear_span?;
        let (origin, strict, method) = match later {
            Later::Function(kind) => (self.origin?.inner(kind), self.strict(), false),
            Later::Method { strict, origin } => (origin?, strict, true),
        };
        if !function.body.is_left_out()
            && (self.in_with
                || function.contains_direct_eval
                || self.source_text().is_empty()
                || !stands_alone(function.parameters, function.body, method))
        {
            return None;
        }
        let outer = function.scopes.function_scope().outer()?;
        let parent = if function.name_scope.is_some() {
            outer.outer()?
        } else {
            outer
        };
        let lazy = LazyFunction {
            parent: parent.clone(),
            variable_scope: self.variable_scope.clone(),
            lexical_scope: self.lexical_scope.clone(),
            binding_identifier: function.name_scope.is_some(),
            strict,
            allow_yield: self.is_generator(),
            allow_await: self.is_async(),
            source_path: self.source_path.clone(),
            origin,
            method,
        };
        let eager = checks_lazy_functions().then(|| {
            if method {
                self.compile_method_now(*function, name.clone(), strict, Some(origin))
            } else {
                self.compile_function_now(*function, name.clone(), Some(origin))
            }
        });
        let kind = function.kind;
        let mut flags = CodeBlockFlags::empty();
        flags.set(CodeBlockFlags::STRICT, strict || function.body.strict());
        flags.set(CodeBlockFlags::IS_ASYNC, kind.is_async());
        flags.set(CodeBlockFlags::IS_GENERATOR, kind.is_generator());
        flags.set(
            CodeBlockFlags::HAS_PROTOTYPE_PROPERTY,
            !method && !kind.is_arrow() && !kind.is_async() && !kind.is_generator(),
        );
        let code = Gc::new(CodeBlock::waiting(
            name.clone(),
            flags,
            function.parameters.length(),
            function.parameters.as_ref().len() as u32,
            if kind.is_arrow() {
                ThisMode::Lexical
            } else {
                ThisMode::Global
            },
            self.source_path.clone(),
            SpannedSourceText::new(self.source_text(), Some(span)),
            Lazy {
                function: lazy,
                compiled: GcRefCell::new(None),
                eager,
            },
        ));
        Some(code)
    }
}

/// Compares a function compiled late with the code compiled with its script.
fn check(code: &CodeBlock, eager: &CodeBlock, later: Result<&CodeBlock, &str>) {
    let found = match later {
        Ok(later) => differences(eager, later),
        Err(error) => vec![error.to_owned()],
    };
    CHECKED.with(|checked| {
        let (all, different) = checked.get();
        checked.set((all + 1, different + u32::from(!found.is_empty())));
        if found.is_empty() || different >= 30 {
            return;
        }
        let text = code
            .source_info
            .text_spanned()
            .to_code_points()
            .map(|text| String::from_utf16_lossy(&text[..text.len().min(160)]))
            .unwrap_or_default();
        eprintln!("lazy check: {} differ in: {text}", found.join(", "));
        if let Ok(later) = later
            && different < 4
            && SHOW.with(|show| *show)
        {
            eprintln!("with the script:\n{eager}\nlater:\n{later}");
        }
    });
}

/// How many functions were checked, and how many of them came out different.
#[doc(hidden)]
#[must_use]
pub fn lazy_check_result() -> (u32, u32) {
    CHECKED.with(Cell::get)
}

/// Gives a function that waited for its first call its code. Anything else is left as it is.
pub(crate) fn compile_waiting(function: &JsObject, context: &mut Context) -> JsResult<()> {
    let code = match function.downcast_ref::<OrdinaryFunction>() {
        Some(function) if function.code.lazy.is_some() => function.code.clone(),
        _ => return Ok(()),
    };
    let Some(lazy) = &code.lazy else {
        return Ok(());
    };
    let compiled = lazy.compiled.borrow().clone();
    let compiled = if let Some(compiled) = compiled {
        compiled
    } else {
        let compiled = compile(&code, context);
        if let Some(eager) = &lazy.eager {
            check(&code, eager, compiled.as_deref().map_err(String::as_str));
        }
        let compiled = compiled.map_err(|error| {
            JsNativeError::syntax()
                .with_message(format!("a function could not be compiled: {error}"))
        })?;
        *lazy.compiled.borrow_mut() = Some(compiled.clone());
        compiled
    };
    if let Some(mut function) = function.downcast_mut::<OrdinaryFunction>() {
        function.code = compiled;
    }
    Ok(())
}

/// Parses, analyzes and compiles a function that waited.
fn compile(code: &CodeBlock, context: &mut Context) -> Result<Gc<CodeBlock>, String> {
    let lazy = &code.lazy.as_ref().ok_or("the function has code")?.function;
    let spanned = code.source_info.text_spanned();
    let span = spanned.span().ok_or("the function has no text")?;
    let text = spanned.to_code_points().ok_or("the function has no text")?;
    let start = spanned
        .source_text()
        .position(span.start())
        .ok_or("the function is outside its script")?;
    let mut parser = Parser::new(Source::from_utf16(&text));
    parser.set_identifier(context.next_parser_identifier());
    if lazy.method {
        let mut method = parser
            .parse_lazy_method(
                start,
                span.start(),
                lazy.strict,
                lazy.origin.module,
                lazy.allow_yield,
                lazy.allow_await,
                context.interner_mut(),
            )
            .map_err(|error| error.to_string())?;
        analyze_lazy_method(
            &mut method,
            lazy.origin.strict,
            &lazy.parent,
            context.interner(),
        )?;
        optimize(&mut method, lazy.origin.optimized, context);
        let function = FunctionSpec::from(&method);
        if function.linear_span != Some(span) {
            return Err("the method's text ends somewhere else".into());
        }
        let FunctionSpec {
            kind,
            parameters,
            body,
            scopes,
            contains_direct_eval,
            ..
        } = function;
        return Ok(FunctionCompiler::new(spanned.clone())
            .name(code.name().clone())
            .generator(kind.is_generator())
            .r#async(kind.is_async())
            .strict(lazy.strict)
            .arrow(kind.is_arrow())
            .method(true)
            .source_path(lazy.source_path.clone())
            .origin(Some(lazy.origin))
            .compile(
                parameters,
                body,
                lazy.variable_scope.clone(),
                lazy.lexical_scope.clone(),
                scopes,
                contains_direct_eval,
                context.interner_mut(),
            ));
    }
    let mut expression = parser
        .parse_lazy_function(
            start,
            span.start(),
            lazy.strict,
            lazy.origin.module,
            lazy.allow_yield,
            lazy.allow_await,
            context.interner_mut(),
        )
        .map_err(|error| error.to_string())?;
    analyze_lazy_function(
        &mut expression,
        lazy.binding_identifier,
        lazy.origin.strict,
        &lazy.parent,
        context.interner(),
    )?;
    optimize(&mut expression, lazy.origin.optimized, context);
    let function: FunctionSpec<'_> = match &expression {
        Expression::FunctionExpression(f) => f.into(),
        Expression::GeneratorExpression(f) => f.into(),
        Expression::AsyncFunctionExpression(f) => f.into(),
        Expression::AsyncGeneratorExpression(f) => f.into(),
        Expression::ArrowFunction(f) => f.into(),
        Expression::AsyncArrowFunction(f) => f.into(),
        _ => return Err("the text is not a function".into()),
    };
    if function.linear_span != Some(span) {
        return Err("the function's text ends somewhere else".into());
    }
    Ok(FunctionCompiler::new(spanned.clone())
        .name(code.name().clone())
        .generator(function.kind.is_generator())
        .r#async(function.kind.is_async())
        .strict(lazy.strict)
        .arrow(function.kind.is_arrow())
        .name_scope(function.name_scope.cloned())
        .source_path(lazy.source_path.clone())
        .origin(Some(lazy.origin))
        .compile(
            function.parameters,
            function.body,
            lazy.variable_scope.clone(),
            lazy.lexical_scope.clone(),
            function.scopes,
            function.contains_direct_eval,
            context.interner_mut(),
        ))
}

/// Optimizes a function read again as the optimizer of its script did. Where only expressions
/// were optimized, dead code stays: the optimizer takes it out of the statements it reaches only.
fn optimize<N>(node: &mut N, optimized: Optimized, context: &mut Context)
where
    N: VisitWith,
{
    let (options, statements) = match optimized {
        Optimized::No => return,
        Optimized::Expressions(options) => (options, false),
        Optimized::Statements(options) => (options, true),
    };
    let before = context.optimizer_options();
    context.set_optimizer_options(if statements {
        options
    } else {
        options.difference(OptimizerOptions::DEAD_CODE_ELIMINATION)
    });
    let mut optimizer = Optimizer::new(context);
    let _ = node.visit_with_mut(&mut optimizer);
    context.set_optimizer_options(before);
}

/// Whether two functions have the same instructions. The sites of tagged templates are numbered
/// per parse, so they differ, and are left out.
fn same_instructions(now: &CodeBlock, later: &CodeBlock) -> bool {
    let instructions = |code: &CodeBlock| {
        let starts: Vec<(usize, Opcode)> = InstructionIterator::new(&code.bytecode)
            .map(|(pc, opcode, _)| (pc, opcode))
            .collect();
        let bytes = &code.bytecode.bytes;
        (0..starts.len())
            .map(|i| {
                let end = starts.get(i + 1).map_or(bytes.len(), |next| next.0);
                (starts[i].1, bytes[starts[i].0..end].to_vec())
            })
            .collect::<Vec<_>>()
    };
    let (a, b) = (instructions(now), instructions(later));
    a.len() == b.len()
        && a.iter().zip(&b).all(|((x, a), (y, b))| {
            x == y
                && if matches!(x, Opcode::TemplateLookup | Opcode::TemplateCreate) {
                    a.len() == b.len()
                } else {
                    a == b
                }
        })
}

/// What differs between a function compiled with its script and the same function compiled later.
fn differences(now: &CodeBlock, later: &CodeBlock) -> Vec<String> {
    let mut found = Vec::new();
    let mut differ = |name: &str, same: bool| {
        if !same {
            found.push(name.to_owned());
        }
    };
    let (a, b) = (now.flags.get().bits(), later.flags.get().bits());
    differ(&format!("flags ({a:#x} and {b:#x})"), a == b);
    differ("length", now.length == later.length);
    differ("parameters", now.parameter_length == later.parameter_length);
    differ("registers", now.register_count == later.register_count);
    differ("this", now.this_mode == later.this_mode);
    differ("bytecode", same_instructions(now, later));
    differ(
        "arguments",
        now.mapped_arguments_binding_indices == later.mapped_arguments_binding_indices,
    );
    differ("handlers", {
        now.handlers.len() == later.handlers.len()
            && now.handlers.iter().zip(&later.handlers).all(|(a, b)| {
                a.start == b.start && a.end == b.end && a.environment_count == b.environment_count
            })
    });
    differ("bindings", {
        now.bindings.len() == later.bindings.len()
            && now.bindings.iter().zip(&later.bindings).all(|(a, b)| {
                a.name() == b.name()
                    && a.scope() == b.scope()
                    && a.binding_index() == b.binding_index()
            })
    });
    differ("caches", {
        now.ic.len() == later.ic.len()
            && now.ic.iter().zip(&later.ic).all(|(a, b)| a.name == b.name)
    });
    differ("positions", {
        let (a, b) = (
            now.source_info.map().entries(),
            later.source_info.map().entries(),
        );
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(a, b)| a.pc == b.pc && a.position == b.position)
    });
    differ("constants", {
        now.constants.len() == later.constants.len()
            && now
                .constants
                .iter()
                .zip(&later.constants)
                .all(|pair| match pair {
                    (Constant::String(a), Constant::String(b)) => a == b,
                    (Constant::BigInt(a), Constant::BigInt(b)) => a == b,
                    (Constant::Scope(a), Constant::Scope(b)) => {
                        a.scope_index() == b.scope_index()
                            && a.num_bindings() == b.num_bindings()
                            && a.num_bindings_non_local() == b.num_bindings_non_local()
                    }
                    (Constant::Function(a), Constant::Function(b)) => {
                        a.lazy.is_some() == b.lazy.is_some()
                            && a.flags.get().bits() == b.flags.get().bits()
                            && a.length == b.length
                            && a.name() == b.name()
                            && a.source_info.text_spanned().span()
                                == b.source_info.text_spanned().span()
                    }
                    _ => false,
                })
    });
    differ("globals", {
        now.global_lexs() == later.global_lexs() && now.global_vars() == later.global_vars()
    });
    found
}

/// Compiles all functions of a script, once with the script as a whole and once with the functions
/// left out that wait for their first call, and compares them. Gives how many there were, and what
/// differs.
#[doc(hidden)]
#[must_use]
pub fn compare_left_out(code: &str) -> (usize, Vec<String>) {
    let (mut whole, mut apart) = (Context::default(), Context::default());
    let compile_script = |leave_out: bool, context: &mut Context| {
        let script = ParsedScript::read(code, leave_out)?;
        let script = Script::from_parsed(script, context).ok()?;
        script.codeblock(context).ok()
    };
    let first = compile_script(false, &mut whole);
    let second = compile_script(true, &mut apart);
    let (Some(first), Some(second)) = (first, second) else {
        return (0, vec!["the script can't be compiled".into()]);
    };
    let (mut all, mut found, mut rest) = (0, Vec::new(), vec![(first, second)]);
    while let Some((mut first, mut second)) = rest.pop() {
        all += 1;
        if first.lazy.is_some() && second.lazy.is_some() {
            match (compile(&first, &mut whole), compile(&second, &mut apart)) {
                (Ok(one), Ok(other)) => (first, second) = (one, other),
                (one, other) => {
                    found.push(format!("{:?} and {:?}", one.err(), other.err()));
                    continue;
                }
            }
        }
        for difference in differences(&first, &second) {
            let name = first.name().to_std_string_escaped();
            found.push(format!("{difference} of {name}"));
        }
        for pair in first.constants.iter().zip(&second.constants) {
            if let (Constant::Function(one), Constant::Function(other)) = pair {
                rest.push((one.clone(), other.clone()));
            }
        }
    }
    (all, found)
}
