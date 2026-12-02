pub mod audio;
pub mod capture;
pub mod codec;
pub mod http;
pub mod input;
pub mod platform;
pub mod tray;
pub(crate) mod sys;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum FfiError {
    #[error("invalid argument")]
    InvalidArg,
    #[error("no new frame available")]
    NoFrame,
    #[error("capture access lost, retrying")]
    AccessLost,
    #[error("codec error (code {0})")]
    Codec(i32),
    #[error("codec needs more input")]
    NeedMoreInput,
    #[error("windows platform error (code {0})")]
    Platform(i32),
    #[error("out of memory")]
    OutOfMemory,
}

impl FfiError {
    pub(crate) fn from_code(code: i32) -> Result<(), Self> {
        match code {
            0 => Ok(()),
            -1 => Err(Self::InvalidArg),
            -2 => Err(Self::NoFrame),
            -3 => Err(Self::AccessLost),
            -4 => Err(Self::Codec(code)),
            -5 => Err(Self::Platform(code)),
            -6 => Err(Self::NeedMoreInput),
            -7 => Err(Self::OutOfMemory),
            other => Err(Self::Platform(other)),
        }
    }
}
