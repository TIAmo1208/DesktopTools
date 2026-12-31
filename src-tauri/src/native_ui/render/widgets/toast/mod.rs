//! 原生消息表面：窗口、绘制资源与指针输入；队列与权威状态仍归 backend/features/notifications。

mod surface;
mod window;

pub(crate) use window::{SETTINGS_CHANGED, paint, window_proc};
// 只由测试使用：保持再导出但不参与生产构建。
#[cfg(test)]
pub(crate) use window::{pointer, surface_is_empty, surface_snapshot};
