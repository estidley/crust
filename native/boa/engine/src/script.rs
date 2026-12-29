//! Boa's implementation of ECMAScript's Scripts.
//!
//! This module contains the [`Script`] type, which represents a [**Script Record**][script].
//!
//! More information:
//!  - [ECMAScript reference][spec]
//!
//! [spec]: https://tc39.es/ecma262/#sec-scripts
//! [script]: https://tc39.es/ecma262/#sec-script-records

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use rustc_hash::FxHashMap;

use boa_gc::{Finalize, Gc, GcRefCell, Trace};
use boa_interner::Interner;
use boa_parser::{Parser, Source, source::ReadChar};

use crate::{
    Context, HostDefined, JsNativeError, JsResult, JsString, JsValue, Module, SpannedSourceText,
    bytecompiler::{ByteCompiler, checks_lazy_functions, global_declaration_instantiation_context},
    environments::EnvironmentStack,
    js_string,
    realm::Realm,
    spanned_source_text::SourceText,
    sys::time::{Duration, Instant},
    vm::{ActiveRunnable, CallFrame, CallFrameFlags, CodeBlock},
};

/// ECMAScript's [**Script Record**][spec].
///
/// [spec]: https://tc39.es/ecma262/#sec-script-records
#[derive(Clone, Trace, Finalize)]
pub struct Script {
    inner: Gc<Inner>,
}

/// A script that was read, but doesn't belong to a context yet.
///
/// Reading a large script takes longer than everything else that has to happen before it can
/// run, and it needs nothing from the context. So another thread can do it.
#[derive(Debug)]
pub struct ParsedScript {
    script: boa_ast::Script,
    /// Stands in for the global scope.
    scope: boa_ast::scope::Scope,
    source: SourceText,
    interner: Interner,
}

// SAFETY: `parse` made all of it, the names and scopes inside have no owners outside of it, and
// parsing leaves nothing behind in the thread. So it goes to another thread as a whole.
unsafe impl Send for ParsedScript {}

impl ParsedScript {
    /// Reads a script that isn't strict from outside, analyzes its scopes, and leaves out the
    /// functions that wait for their first call. Returns `None` if there is an error in it, which
    /// [`Script::parse`] can explain.
    #[must_use]
    pub fn parse(code: &str) -> Option<Self> {
        Self::read(code, !checks_lazy_functions())
    }

    pub(crate) fn read(code: &str, leave_out: bool) -> Option<Self> {
        // Contexts count up from zero.
        static NEXT: AtomicU32 = AtomicU32::new(1 << 31);
        let mut interner = Interner::default();
        let mut parser = Parser::new(Source::from_bytes(code));
        parser.set_identifier(NEXT.fetch_add(1, Ordering::Relaxed));
        let (mut script, source) = parser.parse_script_alone(&mut interner).ok()?;
        let scope = script.analyze_scope_apart(&interner).ok()?;
        if leave_out {
            script.leave_functions_out(&interner);
        }
        Some(Self {
            script,
            scope,
            source: SourceText::with_lines(&source),
            interner,
        })
    }
}

thread_local! {
    /// Scripts that were compiled, as the parser read them. Nobody needs them any more.
    static COMPILED: RefCell<VecDeque<(Instant, ScriptPhase)>> = const { RefCell::new(VecDeque::new()) };
}

/// Frees what the parser made of the scripts that this thread has compiled.
///
/// For a script of a few megabytes that takes tens of milliseconds, right before it can run. So
/// it waits until the thread has nothing else to do.
pub fn forget_compiled() {
    drop(COMPILED.take());
}

/// Retires old syntax trees between tasks on threads that never become idle.
/// Returns the number freed. A single tree cannot be interrupted, so the
/// budget limits when the next one can start, not how long a drop can take.
pub fn forget_overdue(age: Duration, budget: Duration) -> usize {
    COMPILED.with_borrow_mut(|queue| {
        if queue.is_empty() {
            return 0;
        }
        let start = Instant::now();
        let mut freed = 0;
        while queue
            .front()
            .is_some_and(|(when, _)| start.duration_since(*when) >= age)
        {
            drop(queue.pop_front());
            freed += 1;
            if start.elapsed() >= budget {
                break;
            }
        }
        freed
    })
}

impl std::fmt::Debug for Script {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Script")
            .field("realm", &self.inner.realm.addr())
            .field("phase", &self.inner.phase.borrow())
            .field("loaded_modules", &self.inner.loaded_modules)
            .finish()
    }
}

#[derive(Trace, Debug, Finalize)]
enum ScriptPhase {
    Ast(
        #[unsafe_ignore_trace] boa_ast::Script,
        /// The names in it, if they aren't in the context's interner.
        #[unsafe_ignore_trace]
        Option<Interner>,
    ),
    Codeblock(Gc<CodeBlock>),
}

#[derive(Trace, Finalize)]
struct Inner {
    realm: Realm,
    phase: GcRefCell<ScriptPhase>,
    source_text: SourceText,
    loaded_modules: GcRefCell<FxHashMap<JsString, Module>>,
    host_defined: HostDefined,
    path: Option<PathBuf>,
}

impl Script {
    /// Gets the realm of this script.
    #[must_use]
    pub fn realm(&self) -> &Realm {
        &self.inner.realm
    }

    /// Returns the [`ECMAScript specification`][spec] defined [`\[\[HostDefined\]\]`][`HostDefined`] field of the [`Module`].
    ///
    /// [spec]: https://tc39.es/ecma262/#script-record
    #[must_use]
    pub fn host_defined(&self) -> &HostDefined {
        &self.inner.host_defined
    }

    /// Gets the loaded modules of this script.
    pub(crate) fn loaded_modules(&self) -> &GcRefCell<FxHashMap<JsString, Module>> {
        &self.inner.loaded_modules
    }

    /// Abstract operation [`ParseScript ( sourceText, realm, hostDefined )`][spec].
    ///
    /// Parses the provided `src` as an ECMAScript script, returning an error if parsing fails.
    ///
    /// [spec]: https://tc39.es/ecma262/#sec-parse-script
    pub fn parse<R: ReadChar>(
        src: Source<'_, R>,
        realm: Option<Realm>,
        context: &mut Context,
    ) -> JsResult<Self> {
        let path = src.path().map(Path::to_path_buf);
        let mut parser = Parser::new(src);
        parser.set_identifier(context.next_parser_identifier());
        if context.is_strict() {
            parser.set_strict();
        }
        let scope = context.realm().scope().clone();
        let (mut code, source) = parser.parse_script_with_source(&scope, context.interner_mut())?;
        if !context.optimizer_options().is_empty() {
            context.optimize_statement_list(code.statements_mut());
        }

        let source_text = SourceText::new(source);

        Ok(Self {
            inner: Gc::new(Inner {
                realm: realm.unwrap_or_else(|| context.realm().clone()),
                phase: GcRefCell::new(ScriptPhase::Ast(code, None)),
                source_text,
                loaded_modules: GcRefCell::default(),
                host_defined: HostDefined::default(),
                path,
            }),
        })
    }

    /// Makes a script of what another thread may have read.
    ///
    /// # Errors
    ///
    /// Some mistakes in scripts only show together with the ones that ran before.
    pub fn from_parsed(parsed: ParsedScript, context: &mut Context) -> JsResult<Self> {
        let ParsedScript {
            script: mut code,
            scope: apart,
            source,
            interner,
        } = parsed;
        let scope = context.realm().scope().clone();
        let own = std::mem::replace(context.interner_mut(), interner);
        let fits = code.enter_scope(&apart, &scope, context.interner());
        if fits.is_ok() && !context.optimizer_options().is_empty() {
            context.optimize_statement_list(code.statements_mut());
        }
        let interner = std::mem::replace(context.interner_mut(), own);
        if let Err(reason) = fits {
            return Err(JsNativeError::syntax().with_message(reason).into());
        }
        Ok(Self {
            inner: Gc::new(Inner {
                realm: context.realm().clone(),
                phase: GcRefCell::new(ScriptPhase::Ast(code, Some(interner))),
                source_text: source,
                loaded_modules: GcRefCell::default(),
                host_defined: HostDefined::default(),
                path: None,
            }),
        })
    }

    /// Compiles the codeblock of this script.
    ///
    /// This is a no-op if this has been called previously.
    pub fn codeblock(&self, context: &mut Context) -> JsResult<Gc<CodeBlock>> {
        let interner = match &mut *self.inner.phase.borrow_mut() {
            ScriptPhase::Ast(_, interner) => interner.take(),
            ScriptPhase::Codeblock(_) => None,
        };
        let Some(interner) = interner else {
            return self.compile(context);
        };
        let own = std::mem::replace(context.interner_mut(), interner);
        let compiled = self.compile(context);
        let interner = std::mem::replace(context.interner_mut(), own);
        if let ScriptPhase::Ast(_, place) = &mut *self.inner.phase.borrow_mut() {
            // It didn't work, and could be tried again.
            *place = Some(interner);
        }
        compiled
    }

    fn compile(&self, context: &mut Context) -> JsResult<Gc<CodeBlock>> {
        let cb = {
            let phase = self.inner.phase.borrow();
            let source = match &*phase {
                ScriptPhase::Codeblock(codeblock) => return Ok(codeblock.clone()),
                ScriptPhase::Ast(source, _) => source,
            };

            let mut annex_b_function_names = Vec::new();

            global_declaration_instantiation_context(
                &mut annex_b_function_names,
                source,
                self.inner.realm.scope(),
                context,
            )?;

            let spanned_source_text = SpannedSourceText::new_source_only(self.get_source());
            // Script::parse ran the optimizer with these options.
            let options = context.optimizer_options();

            let mut compiler = ByteCompiler::new(
                js_string!("<main>"),
                source.strict(),
                false,
                self.inner.realm.scope().clone(),
                self.inner.realm.scope().clone(),
                false,
                false,
                context.interner_mut(),
                false,
                spanned_source_text,
                self.path().map(Path::to_owned).into(),
            );

            #[cfg(feature = "annex-b")]
            {
                compiler.annex_b_function_names = annex_b_function_names;
            }
            // A direct `eval` changes how the functions around it are analyzed, so with one,
            // functions are all compiled now.
            if !boa_ast::operations::contains(
                source.statements(),
                boa_ast::operations::ContainsSymbol::DirectEval,
            ) {
                compiler.origin = Some(crate::bytecompiler::Origin {
                    strict: source.strict(),
                    module: false,
                    optimized: if options.is_empty() {
                        crate::bytecompiler::Optimized::No
                    } else {
                        crate::bytecompiler::Optimized::Statements(options)
                    },
                });
            }

            compiler.global_declaration_instantiation(source);
            compiler.compile_statement_list(source.statements(), true, false);

            Gc::new(compiler.finish())
        };

        let compiled = ScriptPhase::Codeblock(cb.clone());
        let read = std::mem::replace(&mut *self.inner.phase.borrow_mut(), compiled);
        if matches!(read, ScriptPhase::Ast(..)) {
            COMPILED.with_borrow_mut(|compiled| compiled.push_back((Instant::now(), read)));
        }

        Ok(cb)
    }

    /// Evaluates this script and returns its result.
    ///
    /// Note that this won't run any scheduled promise jobs; you need to call [`Context::run_jobs`]
    /// on the context or [`JobExecutor::run_jobs`] on the provided queue to run them.
    ///
    /// [`JobExecutor::run_jobs`]: crate::job::JobExecutor::run_jobs
    pub fn evaluate(&self, context: &mut Context) -> JsResult<JsValue> {
        self.prepare_run(context)?;
        let record = context.run();

        context.vm.pop_frame();

        record.consume()
    }

    /// Evaluates this script and returns its result, periodically yielding to the executor
    /// in order to avoid blocking the current thread.
    ///
    /// This uses an implementation defined amount of "clock cycles" that need to pass before
    /// execution is suspended. See [`Script::evaluate_async_with_budget`] if you want to also
    /// customize this parameter.
    #[allow(clippy::future_not_send)]
    pub async fn evaluate_async(&self, context: &mut Context) -> JsResult<JsValue> {
        self.evaluate_async_with_budget(context, 256).await
    }

    /// Evaluates this script and returns its result, yielding to the executor each time `budget`
    /// number of "clock cycles" pass.
    ///
    /// Note that "clock cycle" is in quotation marks because we can't determine exactly how many
    /// CPU clock cycles a VM instruction will take, but all instructions have a "cost" associated
    /// with them that depends on their individual complexity. We'd recommend benchmarking with
    /// different budget sizes in order to find the ideal yielding time for your application.
    #[allow(clippy::future_not_send)]
    pub async fn evaluate_async_with_budget(
        &self,
        context: &mut Context,
        budget: u32,
    ) -> JsResult<JsValue> {
        self.prepare_run(context)?;

        let record = context.run_async_with_budget(budget).await;

        context.vm.pop_frame();

        record.consume()
    }

    fn prepare_run(&self, context: &mut Context) -> JsResult<()> {
        let codeblock = self.codeblock(context)?;

        let global_env = EnvironmentStack::new();
        context.vm.push_frame_with_stack(
            CallFrame::new(
                codeblock.clone(),
                Some(ActiveRunnable::Script(self.clone())),
                global_env,
                self.inner.realm.clone(),
            )
            .with_env_fp(0)
            .with_flags(CallFrameFlags::EXIT_EARLY),
            JsValue::undefined(),
            JsValue::null(),
        );

        self.realm().resize_global_env();

        context
            .global_declaration_instantiation(&codeblock)
            .inspect_err(|_| {
                context.vm.pop_frame();
            })?;

        Ok(())
    }

    pub(super) fn path(&self) -> Option<&Path> {
        self.inner.path.as_deref()
    }

    pub(super) fn get_source(&self) -> SourceText {
        self.inner.source_text.clone()
    }
}
