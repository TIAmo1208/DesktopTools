import assert from "node:assert/strict";
import test from "node:test";

import { checkBoundaries } from "./检查架构边界.mjs";

test("架构边界没有新增违规或失效豁免", () => {
    assert.deepEqual(checkBoundaries(process.cwd()), []);
});
