---
status: accepted
---

# 动效编排交给 keyframe，曲线仍由规格表驱动

## 背景

标题悬浮、折叠展开这类动效此前是绘制函数里的手写 `Instant` 插值。规格表已经记录每个元素的 `transition` / `animation`（含 `cubic-bezier(...)`）。后续还要还原：歌词滚动、天气格换尺寸的布局切换、插件自定义动画、浮岛动画——这些需要多关键帧、每段独立曲线、类型泛化（矩形）与中途改目标，不是「一条曲线两个值」能覆盖的。

## 决策

引入 `keyframe`（`=1.1.1`，MIT，纯 Rust）作为**编排层**，`render::motion` 作为规格表与它之间的适配：

- `Curve` 实现 keyframe 的 `EasingFunction`：关键字曲线、`cubic-bezier(x1,y1,x2,y2)`、`steps(n)` 都由规格表的 `TimingFunction` 换算，未知曲线按线性兜底；
- `Motion<T>` 包一层 `AnimationSequence<T>`，对外给：`tween(from, to, duration, curve)`、`keyframes(&[(进度, 值, 曲线)], 时长)`、`delayed(ms)`、`retarget(elapsed, to, duration, curve)`、`value_at(elapsed)`、`done_at(elapsed)`、`from_segment(规格表动效段, ...)`；
- 值类型泛化：`f32`、`[f32; 4]`（矩形，供布局切换）等满足 `CanTween + Clone + Default` 的类型都能直接用；
- 先换库、后接线：现在只接单测，还没有绘制消费者。

## 为什么现在换

自写版本只覆盖「单值 + 起止两点 + 一段曲线」。按后续四类需求（歌词、天气布局切换、插件动画、浮岛）评估，自写要补：多关键帧、每段曲线、类型泛化、retarget、循环/反向/填充，预计 400 行以上且仍在增长；keyframe 已提供轨道与序列，我们只需写「规格表到轨道」的适配。判据（满足任意两条即换）在上一版 ADR 里已列出，这次由用户拍板直接采用。

## 边界

- 不建线程、不取时钟：`value_at(elapsed_ms)` 是纯函数（内部克隆序列后推进，不共享可变状态），时间由常驻循环传入。
- 动画状态归调用方持有，不塞进绘制函数、不放全局静态。
- keyframe 没有弹性/弹簧曲线：需要时另加（不为此再引第二个依赖，先看浮岛的实际需求）。

## 待验证

- 尚未接线：标题工具列与折叠按钮还没有绘制路径，接上时把「悬停开始时间」与「重绘触发」放同一处。
- 插件自定义动画的通道（插件给关键帧与曲线）还没定形状；`Curve` 目前只认 `TimingFunction` 能表达的值。
- 真机 125% 光栅下的观感仍需人眼确认。
