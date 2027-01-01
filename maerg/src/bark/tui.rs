//! Full-screen Markdown workspace. The line-oriented host remains independent.

mod editor;
pub(crate) mod process;
mod render;
pub(crate) mod storage;
mod workspace;

pub(crate) use workspace::{BarkSession, available, run};
