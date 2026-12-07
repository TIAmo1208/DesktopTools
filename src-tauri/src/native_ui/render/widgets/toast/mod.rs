//! 原生消息表面：窗口、绘制资源与指针输入；队列与权威状态仍归 backend/features/notifications。

mod surface;
mod window;

pub(crate) use window::{SETTINGS_CHANGED, paint, pointer, surface_is_empty, surface_snapshot, window_proc};
