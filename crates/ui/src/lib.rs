pub mod app;
pub mod demo;
pub mod worker;

#[cfg(not(target_os = "android"))]
pub mod render_check;

#[cfg(target_os = "android")]
mod android;

pub use app::App;
