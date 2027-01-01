use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::ThreadId;

type Lost = Box<dyn FnOnce(DeviceLostReason, String) + Send + 'static>;
type Handler = Arc<dyn Fn(Error) + Send + Sync>;
struct Scope {
    thread: ThreadId,
    filter: ErrorFilter,
    first: Mutex<Option<Error>>,
}

#[derive(Default)]
pub(super) struct Errors {
    scopes: Mutex<Vec<Arc<Scope>>>,
    uncaptured: Mutex<Option<Handler>>,
    lost: Mutex<Option<Lost>>,
    gone: AtomicBool,
}

pub struct ErrorScopeGuard {
    ctx: Arc<Context>,
    scope: Arc<Scope>,
}

impl ErrorScopeGuard {
    pub fn pop(self) -> impl Future<Output = Option<Error>> {
        std::future::ready(self.scope.first.lock().take())
    }
}

impl Drop for ErrorScopeGuard {
    fn drop(&mut self) {
        self.ctx.errors.scopes.lock().retain(|s| !Arc::ptr_eq(s, &self.scope));
    }
}

impl Device {
    pub fn push_error_scope(&self, filter: ErrorFilter) -> ErrorScopeGuard {
        let scope = Arc::new(Scope { thread: std::thread::current().id(), filter, first: Mutex::new(None) });
        let ctx = self.0.ctx.clone();
        ctx.errors.scopes.lock().push(scope.clone());
        ErrorScopeGuard { ctx, scope }
    }
    pub fn on_uncaptured_error(&self, handler: Handler) {
        *self.0.ctx.errors.uncaptured.lock() = Some(handler);
    }
    pub fn set_device_lost_callback(&self, handler: impl FnOnce(DeviceLostReason, String) + Send + 'static) {
        *self.0.ctx.errors.lost.lock() = Some(Box::new(handler));
    }
    pub fn destroy(&self) {
        self.0.ctx.errors.lost(DeviceLostReason::Destroyed, "Device destroyed".into());
    }
}

impl Errors {
    pub fn gone(&self) -> bool {
        self.gone.load(Ordering::Acquire)
    }

    pub fn lost(&self, reason: DeviceLostReason, message: String) {
        if !self.gone.swap(true, Ordering::AcqRel) {
            let handler = self.lost.lock().take();
            if let Some(handler) = handler {
                handler(reason, message);
            }
        }
    }

    pub fn driver(&self, error: driver::DeviceError) {
        match error {
            driver::DeviceError::Lost => self.lost(DeviceLostReason::Unknown, error.to_string()),
            driver::DeviceError::OutOfMemory => self.report(Error::OutOfMemory { source: error.into() }),
            _ => self.report(Error::Internal { description: error.to_string(), source: error.into() }),
        }
    }
    pub fn invalid(&self, why: impl Into<String>) {
        let description = why.into();
        self.report(Error::Validation { source: description.clone().into(), description });
    }

    fn report(&self, error: Error) {
        let kind = match error {
            Error::Validation { .. } => ErrorFilter::Validation,
            Error::OutOfMemory { .. } => ErrorFilter::OutOfMemory,
            Error::Internal { .. } => ErrorFilter::Internal,
        };
        let current = std::thread::current().id();
        if let Some(scope) = self.scopes.lock().iter().rev().find(|s| s.thread == current && s.filter == kind) {
            scope.first.lock().get_or_insert(error);
            return;
        }
        let handler = self.uncaptured.lock().clone();
        if let Some(handler) = handler {
            handler(error);
        } else {
            panic!("Horizon GPU: {error}");
        }
    }
}
