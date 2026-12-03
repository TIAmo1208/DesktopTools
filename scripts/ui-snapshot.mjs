// 比较正式原生绘制指令，不启动桌面，不比较像素。
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const fixtures = join(root, 'scripts/ui-fixtures');
const readJson = path => JSON.parse(readFileSync(path, 'utf8'));
const show = value => value === undefined ? '（缺失）' : JSON.stringify(value);

// 忽略对象键的排列，但数组顺序就是绘制顺序，不得排序。
function fieldDiff(want, got, path) {
    if (want === got) return;
    if (want && got && typeof want === 'object' && typeof got === 'object' && Array.isArray(want) === Array.isArray(got)) {
        for (const key of new Set([...Object.keys(want), ...Object.keys(got)])) {
            const diff = fieldDiff(want[key], got[key], Array.isArray(want) ? `${path}[${key}]` : `${path}.${key}`);
            if (diff) return diff;
        }
        return;
    }
    return `${path}：预期 ${show(want)}，实测 ${show(got)}`;
}

export function firstDifference(expected, actual) {
    for (const list of [expected, actual]) {
        if (!Array.isArray(list?.commands) || !list.commands.length) throw Error('无效 DrawList：缺少指令或指令为空');
    }
    for (let i = 0; i < Math.max(expected.commands.length, actual.commands.length); i++) {
        const want = expected.commands[i], got = actual.commands[i];
        const diff = fieldDiff(want, got, `第 ${i + 1} 条指令 (${(want ?? got).op})`);
        if (diff) return diff;
    }
}

function main(args) {
    const update = args.includes('--update');
    const components = readdirSync(fixtures).filter(f => f.endsWith('.json')).sort().map(f => f.slice(0, -5));
    const selected = args.filter(arg => arg !== '--update');
    if (selected.length > 1 || selected.some(id => !components.includes(id))) throw Error(`用法：npm run ui:snapshot -- [${components.join('|')}] [--update]`);
    const output = join(root, 'build/ui');
    mkdirSync(output, { recursive: true });
    const temp = mkdtempSync(join(output, 'snapshot-'));
    const actualPath = join(temp, 'draw.json');
    const exe = join(root, 'build/target/debug/desktop-tools.exe');
    // 先收齐真实输出，再更新基线，避免中途绘制失败造成半套快照。
    const updates = new Map();
    let count = 0;
    const failures = []; // 单个样本失败不能让其他组件失去本轮检查。
    try {
        for (const component of selected.length ? selected : components) {
            const cases = readJson(join(fixtures, `${component}.json`));
            if (!Array.isArray(cases) || !cases.length) throw Error(`${component} 缺少夹具`);
            for (const { size, state, theme, dpi } of cases) {
                const name = `${component}-${size}-${state}-${theme}-${dpi}`;
                const baseline = join(output, 'baselines/snapshots', `${name}.json`);
                const result = spawnSync(exe, [`--ui-fixture=${component}`, `--size=${size}`, `--state=${state}`, `--theme=${theme}`, `--dpi=${dpi}`, `--out-json=${actualPath}`], { stdio: 'inherit', windowsHide: true, timeout: 15000 });
                if (result.error) throw result.error;
                if (result.status !== 0) { failures.push(`${name} 绘制失败：${result.status}`); continue; }
                const actual = readJson(actualPath);
                rmSync(actualPath);
                if (update) {
                    firstDifference(actual, actual); // 空输出不能成为基线。
                    if (updates.has(baseline)) throw Error(`重复夹具：${name}`);
                    updates.set(baseline, `{\n  "commands": [\n    ${actual.commands.map(c => JSON.stringify(c)).join(',\n    ')}\n  ]\n}\n`);
                } else {
                    const start = performance.now();
                    let expected;
                    try { expected = readJson(baseline); }
                    catch (error) { failures.push(`${name} 基线读取失败：${error.message}`); continue; }
                    const diff = firstDifference(expected, actual);
                    if (diff) { failures.push(`${name}：${diff}（比较 ${(performance.now() - start).toFixed(2)} ms）`); continue; }
                }
                count++;
            }
        }
        if (failures.length) throw Error(`${failures.join('\n')}\n通过 ${count} 例，失败 ${failures.length} 例；未更新任何基线`);
        if (update) mkdirSync(join(output, 'baselines/snapshots'), { recursive: true });
        for (const [path, data] of updates) writeFileSync(path, data);
        console.log(`${update ? '已更新' : '通过'} ${count} 份原生 DrawList 快照`);
    } finally {
        rmSync(temp, { recursive: true, force: true });
    }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
    try { main(process.argv.slice(2)); } catch (error) { console.error(error.message); process.exitCode = 1; }
}
