//! Horizon tooling primitives for engine developers.
//!
//! Provides Content-Length framing, JSON-RPC 2.0 message correlation, DAP
//! message correlation, LSP/DAP data types, and native process transport.

pub mod bounded;
pub mod dap;
pub mod dap_modules;
pub mod dap_session;
#[cfg(not(target_arch = "wasm32"))]
pub mod debug_session;
pub mod framing;
#[cfg(not(target_arch = "wasm32"))]
pub mod joined_sessions;
pub mod json_numbers;
pub mod jsonrpc;
#[cfg(not(target_arch = "wasm32"))]
pub mod language_server;
pub mod lsp;
pub mod lsp_client;
pub mod lsp_custom;
pub mod lsp_encoding;
pub mod lsp_extras;
pub mod lsp_features;
pub mod lsp_navigation;
pub mod lsp_registry;
pub mod lsp_semantic;
pub mod lsp_session;
pub mod lsp_sync;
#[cfg(not(target_arch = "wasm32"))]
pub mod process;

pub use bounded::{BoundedMap, BoundedQueue};
pub use dap::{DapError, DapEvent, DapFailure, DapMessage, parse_dap_message};
pub use dap_modules::{DebugModule, DebugModuleId, DebugModules, ModulesRefresh};
pub use dap_session::{
    AttachOptions, ConditionFailure, DebugAnswer, DebugBreakpoint, DebugClient, DebugEntity,
    DebugEvaluation,
    DebugEvent, DebugEventKind, DebugException, DebugFrame, DebugFunctionBreakpoint, DebugReply,
    DebugRequestId, DebugScope, DebugSource, DebugSourceContent, DebugState, DebugThread,
    DebugVariable, ExceptionFilter, FileBreakpointStatus, HitCondition, HitKind, LaunchOptions,
    LogPart, log_parts,
};
pub use dap_session::{
    DebugDataBreakpoint, DebugDataBreakpointInfo, DebugGotoTarget, DebugGotoTargets,
    DebugInstruction, DebugInstructionBreakpoint, DebugMemory, DebugReverseRequest, RunInTerminal,
    RunInTerminalOutcome, same_instruction_address,
};
pub use dap_session::{
    DebugFix, DebugJump, DebugTimeline, HIDL_KIND, MOST_TIMELINE_PAGE, TimelineMarker,
    TimelineReverse, TimelineRing, TimelineTick, TimelineTier, parse_fix, parse_jump, parse_timeline,
};
pub use framing::{
    ContentLengthReader, ContentLengthWriter, DEFAULT_KEEP_MOST_BYTES, FramingError,
    encode_framed_message, read_framed_message,
};
pub use json_numbers::{JsonNumberExt, json_i32};
pub use jsonrpc::{
    JsonRpcCodec, JsonRpcError, JsonRpcId, JsonRpcMessage, RemoteError, ResponseCorrelator,
};
pub use lsp::{
    Diagnostic, DiagnosticRelatedInformation, DiagnosticSeverity, DocumentUri, Location,
    LspNotification, LspPosition, LspRange, PositionEncodingKind, PreviousResultId,
    PublishDiagnosticsParams, TextDocumentContentChangeEvent, TextDocumentIdentifier,
    TextDocumentItem, TextDocumentSyncKind, VersionedTextDocumentIdentifier,
    WorkspaceDiagnosticParams, WorkspaceFolder,
};
pub use lsp_registry::{
    ServerRegistration, ServerRegistry, extension_listed, extension_of, server_key,
};

pub use lsp_client::{
    Answer, ClientState, LanguageClient, MAX_KEPT_REPLIES, MAX_PENDING_REQUESTS,
    MAX_SEMANTIC_FILES, Reply, RequestError, RequestId, RequestKind,
};
pub use lsp_custom::{
    CustomError, CustomNotification, CustomRequest, decode_result, encode_params, reply_of,
    result_of,
};
#[cfg(not(target_arch = "wasm32"))]
pub use lsp_custom::CustomPending;
pub use lsp_extras::{
    ColorInformation, ColorPresentationParams, ColorPresentationRequest, DOCUMENT_COLOR_PROVIDER,
    DOCUMENT_LINK_PROVIDER, DocumentColorRequest, DocumentLink, DocumentLinkRequest,
    DocumentLinkResolveRequest, DocumentRequestParams, HIDL_NO_SESSION, HidlCapabilities,
    HidlCapabilitiesRequest, INLINE_VALUE_PROVIDER, InlineValue, InlineValueContext,
    InlineValueEvaluatable, InlineValueParams, InlineValueRequest, InlineValueText,
    InlineValueVariableLookup, LiveValue, LiveValuesCapability, LiveValuesParams,
    LiveValuesRequest, LiveValuesResult, LspColor, RawColorPresentation, is_no_session,
};
pub use lsp_features::{
    CodeAction, CodeDiagnostic, Completion, CompletionDocumentation, CompletionTrigger,
    Completions, Place, RenamePreparation, ResourceOperation, Signature, SignatureHelp, Symbol,
    TextEdit, WorkspaceEdit,
};
pub use lsp_navigation::{
    Call, CallItem, CodeLens, FoldingRange, HierarchyItem, Highlight, HighlightKind, InlayHint,
    TypeItem, WorkspaceSymbol,
};
pub use lsp_semantic::{
    SemanticKind, SemanticLegend, SemanticModifiers, SemanticProvider, SemanticSpan,
    SemanticTokens, SemanticTokensEdit, SemanticTokensState, SemanticUpdate,
};
pub use lsp_session::{
    ClientOptions, EditRequest, FileChange, LanguageSession, PublishedDiagnostics, Question,
    Progress, Refresh, RequestOutcome, Said, ServerCapabilities,
};
pub use lsp_sync::{DocumentSync, LineSplice, file_uri, path_from_uri};

#[cfg(not(target_arch = "wasm32"))]
pub use dap::DapConnection;
#[cfg(not(target_arch = "wasm32"))]
pub use debug_session::{DebugSession, LISTENS as ADAPTER_LISTENS, PORT as ADAPTER_PORT, PendingDebugRequest};
#[cfg(not(target_arch = "wasm32"))]
pub use joined_sessions::{Beside as BesideProgram, SERVES as ADAPTER_SERVES};
#[cfg(not(target_arch = "wasm32"))]
pub use jsonrpc::JsonRpcConnection;
#[cfg(not(target_arch = "wasm32"))]
pub use language_server::{DISPOSE_TIMEOUT, LanguageServer, PendingRequest};
#[cfg(not(target_arch = "wasm32"))]
pub use process::StdioProcess;

#[cfg(test)]
mod tests;
