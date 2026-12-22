//! Requests and notifications of a language server's own, the extensions of the protocol a server
//! names itself (`hidl/layoutTree`, `hidl/migrate`, `hidl/updateKnowledge`).
//!
//! A [`CustomRequest`] ties a method to the type of its parameters and the type of its result, so a
//! host asks with [`LanguageServer::request`] and takes back the result as that type, never a
//! `Value` it has to dig in. The request goes out behind every change already made to the open
//! files, in order, and nothing blocks: the [`CustomPending`] is taken from when the host's tick
//! comes round, or waited for. The id of the answer is the id of the request, an error the server
//! answered with is [`CustomError::Remote`], a server that stopped before it answered is
//! [`CustomError::Stopped`], a request that was cancelled is [`CustomError::Cancelled`], and a result
//! that is not the type that was promised is [`CustomError::Malformed`] with the method it was for.
//! A [`CustomPending`] that is let go of cancels its request and drops its answer.
//!
//! The portable half ([`CustomRequest`], [`CustomError`], [`encode_params`], [`result_of`],
//! [`decode_result`]) is for a host that holds an untyped [`PendingRequest`] (one list of requests
//! of every method) and decodes an answer by what it asked.

use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::jsonrpc::RemoteError;
use crate::lsp_client::{Answer, RequestError};

/// A request a server names itself: the method, what it takes and what it answers with.
pub trait CustomRequest {
    /// The method as the server knows it (`"hidl/layoutTree"`).
    const METHOD: &'static str;
    /// What it takes, written as JSON as the server reads it.
    type Params: Serialize;
    /// What it answers with. `Option<T>` for a server that answers `null` when it has nothing to say.
    type Result: DeserializeOwned;
}

/// A notification a server names itself.
pub trait CustomNotification {
    const METHOD: &'static str;
    type Params: Serialize;
}

/// Why a request of a server's own did not come to a result.
#[derive(Debug, Clone, PartialEq)]
pub enum CustomError {
    /// The parameters could not be written as JSON.
    Encode(String),
    /// The client keeps this method for itself (the lifecycle, cancellation, `textDocument/did*`),
    /// or, for a notification, the server has stopped.
    Reserved(String),
    /// The server answered with an error.
    Remote(RemoteError),
    /// The server stopped, or never started, before it answered. The reason, if there is one.
    Stopped(String),
    /// The request was cancelled, or let go of, before it was answered.
    Cancelled,
    /// The server answered, but not with what the method promises.
    Malformed { method: String, message: String },
}

impl CustomError {
    /// What went wrong, in words.
    pub fn message(&self) -> String {
        self.to_string()
    }

    /// The server's own error code, for an error it answered with.
    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Remote(error) => Some(error.code),
            _ => None,
        }
    }
}

impl fmt::Display for CustomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode(why) => write!(f, "the request could not be written: {why}"),
            Self::Reserved(method) => write!(f, "'{method}' is kept by the client itself"),
            Self::Remote(error) => write!(f, "{} ({})", error.message, error.code),
            Self::Stopped(why) => f.write_str(why),
            Self::Cancelled => f.write_str("the request was cancelled"),
            Self::Malformed { method, message } => {
                write!(f, "'{method}' answered with something unexpected: {message}")
            }
        }
    }
}

impl std::error::Error for CustomError {}

impl From<RequestError> for CustomError {
    fn from(error: RequestError) -> Self {
        match error {
            RequestError::Remote(remote) => Self::Remote(remote),
            RequestError::Stopped(why) => Self::Stopped(why),
        }
    }
}

/// The parameters of `R` as JSON.
pub fn encode_params<R: CustomRequest>(params: &R::Params) -> Result<Value, CustomError> {
    serde_json::to_value(params).map_err(|error| CustomError::Encode(error.to_string()))
}

/// What a request of `method` came to, as the JSON the server answered with (`null` for nothing).
pub fn result_of(method: &str, answer: Answer) -> Result<Value, CustomError> {
    match answer {
        Answer::Custom(value) => Ok(value),
        Answer::Cancelled => Err(CustomError::Cancelled),
        Answer::Failed(error) => Err(error.into()),
        other => Err(CustomError::Malformed {
            method: method.to_owned(),
            message: format!("not an answer to a request of the server's own: {other:?}"),
        }),
    }
}

/// The JSON a server answered with, read as the result `R` promises.
pub fn decode_result<R: CustomRequest>(value: Value) -> Result<R::Result, CustomError> {
    serde_json::from_value(value).map_err(|error| CustomError::Malformed {
        method: R::METHOD.to_owned(),
        message: error.to_string(),
    })
}

/// What an answer comes to for `R`: [`result_of`] then [`decode_result`].
pub fn reply_of<R: CustomRequest>(answer: Answer) -> Result<R::Result, CustomError> {
    decode_result::<R>(result_of(R::METHOD, answer)?)
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::CustomPending;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::marker::PhantomData;
    use std::time::Duration;

    use super::{CustomError, CustomNotification, CustomRequest, encode_params, reply_of};
    use crate::language_server::{LanguageServer, PendingRequest};
    use crate::lsp_client::RequestId;

    /// A request of a server's own that is out, for the host to take the result of when it is there.
    /// Let go of before it is taken, it is cancelled and its answer dropped.
    pub struct CustomPending<R: CustomRequest> {
        inner: PendingRequest,
        taken: bool,
        _request: PhantomData<fn() -> R>,
    }

    impl<R: CustomRequest> CustomPending<R> {
        pub fn id(&self) -> RequestId {
            self.inner.id()
        }

        /// The result if the answer has come, taking it. `None` while it is still out.
        pub fn try_take(&mut self) -> Option<Result<R::Result, CustomError>> {
            let answer = self.inner.try_take()?;
            self.taken = true;
            Some(reply_of::<R>(answer))
        }

        /// Waits for the result. `None` when it did not come in time, it can be waited for again.
        pub fn wait(&mut self, timeout: Duration) -> Option<Result<R::Result, CustomError>> {
            let answer = self.inner.wait(timeout)?;
            self.taken = true;
            Some(reply_of::<R>(answer))
        }

        /// Cancels the request, the server is told and its late answer is let go.
        pub fn cancel(&self) -> bool {
            self.inner.cancel()
        }
    }

    impl<R: CustomRequest> Drop for CustomPending<R> {
        fn drop(&mut self) {
            if !self.taken {
                self.inner.discard();
            }
        }
    }

    impl LanguageServer {
        /// Asks the server for `R`. Nothing blocks. The request goes out behind every change made to
        /// the open files, so the server reads the text the host has.
        pub fn request<R: CustomRequest>(
            &self,
            params: &R::Params,
        ) -> Result<CustomPending<R>, CustomError> {
            let value = encode_params::<R>(params)?;
            let inner = self
                .custom_request(R::METHOD, value)
                .ok_or_else(|| CustomError::Reserved(R::METHOD.to_owned()))?;
            Ok(CustomPending {
                inner,
                taken: false,
                _request: PhantomData,
            })
        }

        /// Tells the server `N`, which wants no answer.
        pub fn notify<N: CustomNotification>(&self, params: &N::Params) -> Result<(), CustomError> {
            let value = serde_json::to_value(params)
                .map_err(|error| CustomError::Encode(error.to_string()))?;
            if self.custom_notification(N::METHOD, value) {
                Ok(())
            } else {
                Err(CustomError::Reserved(N::METHOD.to_owned()))
            }
        }
    }
}
