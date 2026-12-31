import test from "node:test"; // Node 内置测试入口。
import assert from "node:assert/strict"; // 严格断言。
import { readFile } from "node:fs/promises"; // 读取 Cargo 配置。

const cargo = await readFile(new URL("../src-tauri/Cargo.toml", import.meta.url), "utf8"); // Rust 应用构建配置。
const 图像解码依赖 = ["image", "zune-jpeg", "zune-core", "png", "fdeflate", "gif", "weezl", "image-webp"]; // 悬停预览解码热路径上的依赖。

// 开发与测试构建里，这些依赖未优化时大图整帧解码要几十秒；缺少任一项都会把预览卡在加载态。
test("开发与测试构建为图像解码依赖开启发布级优化", () => {
    for (const profile of ["dev", "test"]) {
        for (const 依赖 of 图像解码依赖) {
            const 节 = `[profile.${profile}.package.${依赖}]`;
            const 起点 = cargo.indexOf(节);
            assert.notEqual(起点, -1, `缺少 ${节}`);
            const 下一个 = cargo.indexOf("\n[", 起点 + 节.length);
            const 块 = cargo.slice(起点, 下一个 === -1 ? undefined : 下一个);
            assert.match(块, /opt-level\s*=\s*3/, `${节} 应设 opt-level = 3`);
        }
    }
});
