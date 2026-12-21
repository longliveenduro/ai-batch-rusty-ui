//! GUI-freie Job-Orchestrierung (Start, Tokio-Polling, Abbruch, Löschen, Übernahme).
//!
//! Kapselt den gesamten Lebenszyklus von Batch- und Hintergrund-Jobs unabhängig von
//! Tauri oder der UI, sodass er vollständig offline gegen `BatchProvider`-Fakes
//! getestet werden kann.

pub mod events;
pub mod factory;
pub mod policy;
pub mod reuse;
pub mod runner;
pub mod start;

pub use events::{JobEvent, JobEventSink, NoopEventSink};
pub use factory::{
    DefaultProviderFactory, JobNamer, ProviderFactory, missing_key_message,
    unready_provider_message,
};
pub use policy::{
    MAX_POLL_ERRORS, POLL_INTERVAL, PollAction, PollOutcome, is_fatal_poll_error, poll_outcome,
};
pub use reuse::{MIN_OUTPUT_TOKENS, ReusedInputs, continue_conversation, reuse_inputs};
pub use runner::{JobRunner, StartedJob};
pub use start::{PreparedStart, StartJobRequest, placeholder_entry, prepare_start};
