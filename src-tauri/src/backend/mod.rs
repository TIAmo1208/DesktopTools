//! 后端：执行操作、维护权威状态。
//!
//! 应用编排、命令边界、产品功能、平台适配与基础设施都在这里；原生界面归 `native_ui`。

pub mod app;
pub(crate) mod command_bridge;
pub(crate) mod commands;
pub(crate) mod drop_bridge;
pub(crate) mod features;
pub mod infrastructure;
pub(crate) mod platform;
