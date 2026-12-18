//! The client for the Shields pop-down browser, which isn't a tab.

use crate::{pages, ui};
use cef::*;

wrap_client! {
    pub struct PanelClient;

    impl Client {
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(PanelLifeSpan::new())
        }
    }
}

wrap_life_span_handler! {
    struct PanelLifeSpan;

    impl LifeSpanHandler {
        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                pages::panel_created(browser);
                ui::panel_browser_created(browser);
            }
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                pages::closed(browser);
            }
        }
    }
}
