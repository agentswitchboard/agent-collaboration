//! A cancellable platform turn, available to both reply tasks and alarm passes.
use central_storage::StoreFailure;
use central_storage::StoreFailure::Unavailable;
use js_sys::{Function, Object, Promise, Reflect, futures::JsFuture};
use web_sys::AbortController;
use worker::send::SendFuture;
use worker::wasm_bindgen::{JsCast, JsValue};

/// One platform turn only before work following a header-only response or
/// between passes of the same claim (at most three). Nothing relies on the
/// duration. There is no idle timer and the stored alarm covers eviction.
pub(super) fn yield_worker_due_batches()
-> futures_util::future::BoxFuture<'static, Result<(), StoreFailure>> {
    Box::pin(SendFuture::new(async {
        let controller = AbortController::new().map_err(|_| Unavailable)?;
        let cancellation = PendingYield(Some(controller));
        let options = Object::new();
        let signal = cancellation.0.as_ref().ok_or(Unavailable)?.signal();
        Reflect::set(&options, &JsValue::from_str("signal"), signal.as_ref())
            .map_err(|_| Unavailable)?;
        #[cfg(feature = "test-support")]
        worker::console_log!("Central due yield scheduled");
        let scheduler = Reflect::get(&js_sys::global(), &JsValue::from_str("scheduler"))
            .map_err(|_| Unavailable)?;
        let wait = Reflect::get(&scheduler, &JsValue::from_str("wait"))
            .and_then(JsCast::dyn_into::<Function>)
            .map_err(|_| Unavailable)?;
        let promise = wait
            .call2(&scheduler, &JsValue::from(1), options.as_ref())
            .and_then(JsCast::dyn_into::<Promise>)
            .map_err(|_| Unavailable)?;
        let result = JsFuture::from(promise).await;
        cancellation.settle();
        #[cfg(feature = "test-support")]
        worker::console_log!("Central due yield settled");
        result.map(|_| ()).map_err(|_| Unavailable)
    }))
}

struct PendingYield(Option<AbortController>);

impl PendingYield {
    fn settle(mut self) {
        self.0.take();
    }
}

impl Drop for PendingYield {
    fn drop(&mut self) {
        if let Some(controller) = self.0.take() {
            controller.abort();
        }
    }
}
