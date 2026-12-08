pub mod app;
pub mod cli;
pub mod config;
pub mod history;
pub mod huawei;
pub mod logging;
pub mod mock;
pub mod modbus;
pub mod poller;
pub mod tui;

pub const APP_NAME: &str = "HomePVAdmin";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
