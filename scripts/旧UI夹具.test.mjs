// 旧 UI 夹具的纯函数测试：几何同构判定、容差边界与参考 DPI 一致性。
// 不启动浏览器、不读对照项目，只验证对比工具本身的可信度。
import assert from "node:assert/strict";
import test from "node:test";

import { 读取绘制样式, 比较几何, 检查参考DPI一致 } from "./旧UI夹具.mjs";

// Rust 消费者需要完整 CSS 字符串，尤其不能丢掉四边值和曲线的逗号。
test("语义规格保留完整绘制字段与缓动曲线", () =>
{
    const 曲线 = "cubic-bezier(0.2, 0, 0, 1)";
    const 必需 = { display: "flex", "flex-direction": "row", gap: "4px 8px", padding: "1px 2px 3px 4px", "align-items": "center", "font-size": "13px", "line-height": "normal", "font-weight": "600", "border-radius": "50%", background: "rgb(1, 2, 3)", opacity: "0.75", transition: `opacity 0.2s ${曲线}`, animation: `1s ${曲线} pulse`, "transition-timing-function": 曲线, "animation-timing-function": 曲线 };
    const 实际 = 读取绘制样式({ getPropertyValue: (键) => 必需[键] ?? "" });
    for (const [键, 值] of Object.entries(必需)) assert.equal(实际[键], 值, 键);
});

// 造一个最小 capture；元素只有清单里 music 屏的 frame 与 music.content。
function 造条目(覆盖 = {})
{
    return {
        screen: "music",
        variant: { size: "宽", width: 420, height: 200, theme: "dark", dpi: 1, state: "播放中" },
        elements: [
            { key: "frame", index: 0, present: true, rect: { x: 0, y: 0, width: 420, height: 200 }, fontSize: 13, fontWeight: 400, color: "#e8eff0ff", backgroundColor: "#20262894", borderRadius: 6, opacity: 1 },
            { key: "music.content", index: 0, present: true, rect: { x: 12, y: 40, width: 396, height: 148 }, fontSize: 13, fontWeight: 400, color: "#e8eff0ff", backgroundColor: null, borderRadius: 0, opacity: 1 },
            { key: "music.title", index: 0, present: false, rect: null, fontSize: null, fontWeight: null, color: null, backgroundColor: null, borderRadius: null, opacity: null },
        ],
        ...覆盖,
    };
}

// 参考与原生完全一致时不算问题。
test("同构且数值一致时没有结构或数值问题", () =>
{
    const 参考 = { schema: "desktop-tools/geometry@1", captures: [造条目()] };
    const 原生 = { schema: "desktop-tools/geometry@1", captures: [造条目()] };
    const 结果 = 比较几何(参考, 原生);
    assert.equal(结果.统计.结构问题数, 0);
    assert.equal(结果.统计.数值问题数, 0);
});

// schema 不符属于结构问题。
test("schema 不同判结构问题", () =>
{
    const 结果 = 比较几何({ schema: "desktop-tools/geometry@1", captures: [] }, { schema: "desktop-tools/other", captures: [] });
    assert.ok(结果.结构问题.some((问题) => 问题.类型 === "schema"));
});

// 原生缺少整个变体属于结构问题。
test("原生缺少变体判结构问题", () =>
{
    const 结果 = 比较几何({ schema: "desktop-tools/geometry@1", captures: [造条目()] }, { schema: "desktop-tools/geometry@1", captures: [] });
    assert.equal(结果.统计.结构问题数, 1);
    assert.equal(结果.结构问题[0].类型, "缺少原生变体");
});

// 原生缺少清单要求的元素键属于结构问题。
test("缺少元素键判结构问题", () =>
{
    const 缺键 = 造条目();
    缺键.elements = 缺键.elements.filter((元素) => 元素.key !== "music.content");
    const 结果 = 比较几何({ schema: "desktop-tools/geometry@1", captures: [造条目()] }, { schema: "desktop-tools/geometry@1", captures: [缺键] });
    assert.ok(结果.结构问题.some((问题) => 问题.类型 === "缺少元素键" && 问题.元素 === "music.content"));
});

// 位置差 1 DIP 在容差内，1.5 DIP 超差。
test("位置容差按 ±1 DIP 判定", () =>
{
    const 差一点 = 造条目();
    差一点.elements[0].rect = { x: 1, y: 0, width: 420, height: 200 };
    assert.equal(比较几何({ schema: "desktop-tools/geometry@1", captures: [造条目()] }, { schema: "desktop-tools/geometry@1", captures: [差一点] }).统计.数值问题数, 0);
    const 超差 = 造条目();
    超差.elements[0].rect = { x: 1.5, y: 0, width: 420, height: 200 };
    const 结果 = 比较几何({ schema: "desktop-tools/geometry@1", captures: [造条目()] }, { schema: "desktop-tools/geometry@1", captures: [超差] });
    assert.equal(结果.统计.数值问题数, 1);
    assert.equal(结果.数值问题[0].类型, "位置超差");
    assert.equal(结果.统计.按元素键.frame.位置超差, 1);
});

// 字号、字重、颜色、透明度按精确判定。
test("字号与颜色不同判数值问题", () =>
{
    const 改样式 = 造条目();
    改样式.elements[1] = { ...改样式.elements[1], fontSize: 12, color: "#ffffffff", opacity: 0.8 };
    const 结果 = 比较几何({ schema: "desktop-tools/geometry@1", captures: [造条目()] }, { schema: "desktop-tools/geometry@1", captures: [改样式] });
    const 类型 = 结果.数值问题.map((问题) => 问题.类型).sort();
    assert.deepEqual(类型, ["color不一致", "fontSize不一致", "opacity不一致"]);
});

// 在场标记不一致时记「未绘制」，不拿空矩形当数值通过，也不算结构错误。
test("在场标记不一致记未绘制且跳过数值比较", () =>
{
    const 原生 = 造条目();
    原生.elements[2] = { ...原生.elements[2], present: true, rect: { x: 0, y: 0, width: 10, height: 10 } };
    const 结果 = 比较几何({ schema: "desktop-tools/geometry@1", captures: [造条目()] }, { schema: "desktop-tools/geometry@1", captures: [原生] });
    assert.equal(结果.统计.结构问题数, 0);
    assert.equal(结果.统计.未绘制数, 1);
    assert.equal(结果.统计.数值问题数, 0);
    assert.equal(结果.统计.按元素键["music.title"].未绘制, 1);
});

// 参考夹具自身在 100% 与 125% 下的 DIP 几何必须一致。
test("参考 DPI 一致检查发现 DIP 漂移", () =>
{
    const 百 = 造条目();
    const 百二五 = 造条目({ variant: { size: "宽", width: 420, height: 200, theme: "dark", dpi: 1.25, state: "播放中" } });
    百二五.elements[1].rect = { x: 12, y: 40, width: 397, height: 148 };
    const 问题 = 检查参考DPI一致({ captures: [百, 百二五] });
    assert.equal(问题.length, 1);
    assert.equal(问题[0].元素, "music.content");
    assert.equal(问题[0].字段, "width");
});
