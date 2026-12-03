import { test } from 'node:test';
import assert from 'node:assert/strict';
import { firstDifference } from './ui-snapshot.mjs';

const fill = { op: 'fill_round_rect', rect: { x: 4 } };
const text = { op: 'text', size: 14 };
const baseline = { commands: [fill, text] };

test('字号、内边距与缺失指令都定位到第一条变化，不受对象键顺序影响', () => {
    assert.match(firstDifference(baseline, { commands: [fill, { ...text, size: 15 }] }), /第 2 条指令 \(text\)\.size：预期 14，实测 15/);
    assert.match(firstDifference(baseline, { commands: [{ ...fill, rect: { x: 5 } }, text] }), /第 1 条指令 .*\.rect\.x：预期 4，实测 5/);
    assert.match(firstDifference(baseline, { commands: [fill] }), /第 2 条指令 .*实测 （缺失）/);
    assert.equal(firstDifference(baseline, { commands: [fill, { size: 14, op: 'text' }] }), undefined);
    assert.throws(() => firstDifference(baseline, {}), /无效 DrawList/);
});
