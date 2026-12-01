import assert from "node:assert/strict";
import test from "node:test";
import { pluginAssetUrl } from "./pluginAssets.ts";

test("插件资产只接受合法相对路径", () => {
    assert.equal(pluginAssetUrl("DSH 接入/icon.svg"), "/plugins/DSH 接入/icon.svg");
    for (const bad of ["", "/abs/icon.svg", "../icon.svg", "sub/../icon.svg", "sub//icon.svg", "./icon.svg"])
        assert.equal(pluginAssetUrl(bad), undefined); // 与脚本共用同一条相对路径边界。
});
