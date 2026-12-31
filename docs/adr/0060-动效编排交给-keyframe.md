---
status: accepted
---

# 动效编排交给 keyframe

## 背景

标题悬浮、布局切换和插件动画需要关键帧、逐段曲线、延迟与中途改目标。手写的起止点插值会让各处重复处理时间和状态切换。

## 决策

引入 `keyframe`（`=1.1.1`，MIT，纯 Rust）作为**编排层**，`render::motion` 提供原生动效入口：

- `Curve` 实现 keyframe 的 `EasingFunction`，调用方直接传入关键字曲线、`CubicBezier` 或阶梯曲线。
- `Motion<T>` 包一层 `AnimationSequence<T>`，对外给：`tween(from, to, duration, curve)`、`keyframes(&[(进度, 值, 曲线)], 时长)`、`delayed(ms)`、`retarget(elapsed, to, duration, curve)`、`value_at(elapsed)`、`done_at(elapsed)`；
- 值类型泛化：`f32`、`[f32; 4]`（矩形，供布局切换）等满足 `CanTween + Clone + Default` 的类型都能直接用；
- 音乐与天气格子已有的 `frame.header.commands` 命令组按 200 ms `EaseOut` 淡入淡出。常驻循环按实例维护悬停目标、传入单调时间并触发所属屏重绘；反向时从当前采样值 `retarget`，结束后不再为该动效请求重绘。固定按钮直接取不透明终态。

## 边界

- 不建线程、不取时钟：`value_at(elapsed_ms)` 是纯函数（内部克隆序列后推进，不共享可变状态），时间由常驻循环传入。
- 动画状态归调用方持有，不塞进绘制函数、不放全局静态。
- keyframe 没有弹性/弹簧曲线：需要时另加（不为此再引第二个依赖，先看浮岛的实际需求）。

## 待验证

- 围栏标题工具列已走同一条 `HeaderCommands` 悬停轨道（展开透明、悬停 200 ms 淡入，固定按钮直接取终态）；排序/平铺按钮的点击命令尚未接线。
- 插件自定义动画目前只有「格子根节点整格透明度」一个通道：插件在帧数据里给关键帧、总时长与逐段曲线，宿主翻译成 `Motion::keyframes` 并按常驻循环的单调时间采样；采样不重跑插件代码、不重新布局，走完保持末帧。`cubic-bezier(...)` 与 `steps(n)` 支持；其它曲线按线性降级并记一次带插件与实例身份的日志。
- 真机 125% 光栅下的观感仍需人眼确认。
