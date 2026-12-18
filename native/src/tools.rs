//! Functions in Rust that the code in `web/` calls directly. Pages don't see them.

use crate::{canvas, crypto, database, dialogs, media, wasm};
use boa_engine::object::JsObject;
use boa_engine::property::Attribute;
use boa_engine::{Context, js_string};

pub fn give_to_pages() {
    Context::extend_all(|context| {
        let tools = JsObject::with_null_proto();
        wasm::add_to(&tools, context)?;
        database::add_to(&tools, context)?;
        canvas::add_to(&tools, context)?;
        media::add_to(&tools, context)?;
        crypto::add_to(&tools, context)?;
        dialogs::add_to(&tools, context)?;
        // `web/start.js` takes this away again before a page's own scripts run.
        let name = js_string!("__crust_tools");
        context.register_global_property(name, tools, Attribute::all())
    });
}
