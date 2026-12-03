import assert from 'node:assert/strict';
import { test } from 'node:test';
import { coalesce } from './ui-workbench.mjs';

test('构建中的连续保存只安排一次补跑，两个构建不并发', async () => {
    let calls = 0, active = 0;
    const gate = Promise.withResolvers();
    const refresh = coalesce(async () => {
        assert.equal(++active, 1);
        if (++calls === 1) await gate.promise;
        active--;
    }, error => { throw error; });
    const first = refresh(); await refresh(); await refresh();
    gate.resolve(); await first;
    assert.equal(calls, 2);
});
