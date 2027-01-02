pub mod archive;
pub mod buffers;
pub mod bytecode;
pub mod crypto;
pub mod gamepad;
#[cfg(not(target_arch = "wasm32"))]
pub mod hotkeys;
pub mod ini;
pub mod profile;
pub mod program;
pub mod text_files;
pub mod value;
pub mod vfs;

pub const INSTANCE_BASE: i32 = 100_000;

pub use program::Program;
pub use value::Value;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug)]
pub struct Error(String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn context(self, label: &str) -> Self {
        Self(format!("{label}: {}", self.0))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self(error.to_string())
    }
}
