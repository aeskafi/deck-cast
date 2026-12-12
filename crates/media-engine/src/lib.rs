pub mod audio;
pub mod capture;
pub mod codec;
pub mod diagnostics;
pub mod pipeline;
pub mod portal;
pub mod traits;
pub mod transport;

pub use audio::{AudioControlState, AudioReceiverHandle, AudioSenderHandle};
pub use capture::{select_capture_backend, CaptureBackendKind, CaptureSelection};
pub use codec::{
    select_decoder, select_encoder, AnnexBFrameSplitter, DecoderSelection, EncoderSelection,
};
pub use diagnostics::{
    run_system_diagnostics, DiagnosticCheck, DiagnosticReport, DiagnosticStatus,
};
pub use pipeline::{
    now_unix_us, VideoReceiverHandle, VideoSenderHandle, VideoSenderStartResult,
};
pub use traits::{
    CaptureBackend, CodecBackend, DecodedVideoFrame, LatestFrameSlot, MediaTransport,
};
pub use transport::UdpMediaTransport;
