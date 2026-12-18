//! Synchronous ES module loading, caching, and evaluation.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

use boa_engine::builtins::promise::PromiseState;
use boa_engine::module::{Module, ModuleLoader, ModuleRequest, Referrer};
use boa_engine::object::{FunctionObjectBuilder, JsObject};
use boa_engine::{
    Context, JsArgs, JsError, JsNativeError, JsResult, JsValue, NativeFunction, Source, js_string,
};
use url::Url;

use super::{ScriptRuntime, events::report_js_error};
use crate::fetch::{FetchError, ScriptFetcher, document_may_load};

/// A [`ModuleLoader`] which fetches ES module imports synchronously via the
/// document's [`ScriptFetcher`], resolving specifiers as URLs (relative to the
/// importing module, or to the document base URL).
pub(super) struct BlitzModuleLoader {
    fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>,
    base_url: Option<Url>,
    /// Modules already fetched and parsed, keyed by resolved URL. Serving
    /// repeat imports from here breaks import cycles (e.g. `a.js` importing
    /// `b.js` which imports `a.js`), which would otherwise load forever.
    modules: RefCell<HashMap<Url, Module>>,
}

impl BlitzModuleLoader {
    pub(super) fn new(fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>>, base_url: Option<Url>) -> Self {
        Self {
            fetcher,
            base_url,
            modules: RefCell::new(HashMap::new()),
        }
    }

    fn resolve_specifier(&self, referrer: &Referrer, specifier: &str) -> Option<Url> {
        if let Ok(url) = Url::parse(specifier) {
            return Some(url);
        }
        let referrer_url = referrer
            .path()
            .and_then(|path| path.to_str())
            .and_then(|path| Url::parse(path).ok());
        let base = referrer_url.or_else(|| self.base_url.clone())?;
        base.join(specifier).ok()
    }

    fn get(&self, url: &Url) -> Option<Module> {
        self.modules.borrow().get(url).cloned()
    }

    /// Removes modules that are still unlinked (e.g. after a failed load or link)
    /// so their parsed ASTs are not kept pinned in the loader cache.
    fn drop_unlinked(&self) -> bool {
        let mut modules = self.modules.borrow_mut();
        let before = modules.len();
        modules.retain(|_, module| !module.is_unlinked());
        modules.len() < before
    }

    fn insert(&self, url: Url, module: Module) {
        self.modules.borrow_mut().insert(url, module);
    }
}

impl ModuleLoader for BlitzModuleLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        referrer: Referrer,
        request: ModuleRequest,
        context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        let specifier = request.specifier().to_std_string_escaped();
        let url = self
            .resolve_specifier(&referrer, &specifier)
            .ok_or_else(|| {
                JsError::from(
                    JsNativeError::typ()
                        .with_message(format!("could not resolve module specifier {specifier:?}")),
                )
            })?;
        if let Some(module) = self.get(&url) {
            return Ok(module);
        }
        let result = if document_may_load(self.base_url.as_ref(), &url) {
            self.fetcher.borrow().fetch(&url)
        } else {
            Err(FetchError::Forbidden(url.clone()))
        };
        let code = result.map_err(|error| {
            JsError::from(
                JsNativeError::typ().with_message(format!("failed to fetch module {url}: {error}")),
            )
        })?;
        let source = Source::from_reader(code.as_bytes(), Some(Path::new(url.as_str())));
        let module = Module::parse(source, None, &mut context.borrow_mut())?;
        self.insert(url, module.clone());
        Ok(module)
    }

    fn init_import_meta(
        self: Rc<Self>,
        import_meta: &JsObject,
        module: &Module,
        context: &mut Context,
    ) {
        let module_url = module
            .path()
            .and_then(|path| path.to_str())
            .and_then(|path| Url::parse(path).ok())
            .or_else(|| self.base_url.clone());
        let Some(module_url) = module_url else {
            return;
        };
        let url_str = module_url.as_str().to_owned();
        let _ = import_meta.create_data_property_or_throw(
            js_string!("url"),
            JsValue::from(js_string!(url_str.as_str())),
            context,
        );

        let resolve_fn = FunctionObjectBuilder::new(
            context.realm(),
            NativeFunction::from_copy_closure_with_captures(
                |_this, args, base_str, ctx| {
                    let specifier = args
                        .get_or_undefined(0)
                        .to_string(ctx)?
                        .to_std_string_escaped();
                    let base = Url::parse(base_str).map_err(|err| {
                        JsNativeError::typ()
                            .with_message(format!("invalid module base URL {base_str:?}: {err}"))
                    })?;
                    let resolved = Url::parse(&specifier)
                        .or_else(|_| base.join(&specifier))
                        .map_err(|err| {
                            JsNativeError::typ().with_message(format!(
                                "could not resolve specifier {specifier:?}: {err}"
                            ))
                        })?;
                    Ok(JsValue::from(js_string!(resolved.as_str())))
                },
                url_str,
            ),
        )
        .name(js_string!("resolve"))
        .length(1)
        .build();
        let _ = import_meta.create_data_property_or_throw(
            js_string!("resolve"),
            JsValue::from(resolve_fn),
            context,
        );
    }
}

impl ScriptRuntime {
    /// Evaluate an ES module script: parse it, load its imports (via the module
    /// loader), then link and evaluate it. Uncaught errors are logged (but not
    /// propagated), matching [`eval`](Self::eval).
    pub fn eval_module(&mut self, code: &str, url: Option<&Url>) {
        let description = url
            .map(Url::as_str)
            .unwrap_or("<inline module>")
            .to_string();
        let path = url.map(|url| Path::new(url.as_str()));
        let source = Source::from_reader(code.as_bytes(), path);

        let module = match Module::parse(source, None, &mut self.context) {
            Ok(module) => module,
            Err(error) => {
                report_js_error(&self.ctx, &mut self.context, &description, &error);
                return;
            }
        };
        // Register the module so that imports resolving to this URL (including
        // circular ones) reuse it rather than re-fetching
        if let Some(url) = url
            && self.module_loader.get(url).is_none()
        {
            self.module_loader.insert(url.clone(), module.clone());
        }

        let promise = module.load_link_evaluate(&mut self.context);
        self.run_jobs(&description);
        if let PromiseState::Rejected(reason) = promise.state() {
            report_js_error(
                &self.ctx,
                &mut self.context,
                &description,
                &JsError::from_opaque(reason),
            );
            drop(promise);
            drop(module);
            if self.module_loader.drop_unlinked() {
                boa_gc::force_collect();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fetch::FetchError;
    use std::collections::HashMap;

    struct MapFetcher(HashMap<String, String>);

    impl ScriptFetcher for MapFetcher {
        fn fetch(&self, url: &Url) -> Result<String, FetchError> {
            self.0
                .get(url.as_str())
                .cloned()
                .ok_or_else(|| FetchError::Io(std::io::ErrorKind::NotFound.into()))
        }
    }

    #[test]
    fn import_meta_url_and_resolve_work_for_inline_and_imported_modules() {
        let mut files = HashMap::new();
        files.insert(
            "https://example.test/js/lib.mjs".to_owned(),
            r#"
                export const metaUrl = import.meta.url;
                export const metaObj = (() => { const m = import.meta; return m.url; })();
                export const resolved = import.meta.resolve('./child.mjs');
            "#
            .to_owned(),
        );
        let base = Url::parse("https://example.test/page.html").unwrap();
        let fetcher: Rc<RefCell<Box<dyn ScriptFetcher>>> =
            Rc::new(RefCell::new(Box::new(MapFetcher(files))));
        let loader = Rc::new(BlitzModuleLoader::new(fetcher, Some(base.clone())));
        let mut context = Context::builder()
            .module_loader(loader.clone())
            .build()
            .unwrap();

        let inline = r#"
            import { metaUrl, metaObj, resolved } from './js/lib.mjs';
            globalThis.__res = [
                import.meta.url,
                import.meta.resolve('./other.mjs'),
                metaUrl,
                metaObj,
                resolved,
            ].join('|');
        "#;
        let module = Module::parse(Source::from_bytes(inline), None, &mut context).unwrap();
        let promise = module.load_link_evaluate(&mut context);
        context.run_jobs().unwrap();
        assert!(matches!(promise.state(), PromiseState::Fulfilled(_)));
        let out = context
            .global_object()
            .get(js_string!("__res"), &mut context)
            .unwrap()
            .to_string(&mut context)
            .unwrap()
            .to_std_string_escaped();
        assert_eq!(
            out,
            "https://example.test/page.html|https://example.test/other.mjs|https://example.test/js/lib.mjs|https://example.test/js/lib.mjs|https://example.test/js/child.mjs"
        );
    }
}
