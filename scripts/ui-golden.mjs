// WARP 固定为比较两侧的设备类型；默认永不写本机基准图。
import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { rasterCases } from './ui-fixtures/golden-cases.mjs';

function run() {
    const args = process.argv.slice(2);
    if (args.length && !(args.length === 1 && args[0] === '--update')) throw Error('用法：npm run ui:golden [-- --update]');
    const update = args.length === 1;
    const root = fileURLToPath(new URL('../', import.meta.url));
    const baselines = join(root, 'build/ui/baselines/golden');
    const output = join(root, 'build/ui/golden');
    mkdirSync(output, { recursive: true });
    const dir = mkdtempSync(join(output, 'run-'));
    const call = (bin, flags) => {
        const r = spawnSync(join(root, `build/target/debug/${bin}.exe`), flags, { cwd: root, stdio: 'inherit', windowsHide: true, timeout: 30000 });
        if (r.error) throw r.error;
        return r.status;
    };
    const updates = [], failures = [];
    for (const { component, size, state, theme, dpi } of rasterCases) {
        const key = `${component}-${size}-${state}-${theme}-${dpi}`;
        const actual = join(dir, `${key}.png`), baseline = join(baselines, `${key}.png`);
        const status = call('desktop-tools', [`--ui-fixture=${component}`, `--size=${size}`, `--state=${state}`, `--theme=${theme}`, `--dpi=${dpi}`, '--warp', `--render-png=${actual}`, `--out-json=${join(dir, `${key}.json`)}`]);
        if (status !== 0) { failures.push(`${key}：渲染或不变量检查失败（${status}）`); continue; }
        if (update) { updates.push([actual, baseline]); continue; }
        if (!existsSync(baseline)) { failures.push(`${key}：缺少本机基准，不自动接受实际图`); continue; }
        const code = call('ui-golden-diff', [baseline, actual, join(dir, `${key}-heat.png`), join(dir, `${key}-report.json`)]);
        if (code !== 0) failures.push(`${key}：${code === 1 ? '像素回归或尺寸不同' : '比较器错误'}（${code}）`);
    }
    console.log(`本次像素证据：${dir}`);
    if (failures.length) throw Error(failures.join('\n'));
    if (update) { mkdirSync(baselines, { recursive: true }); for (const [from,to] of updates) copyFileSync(from, to); }
    console.log(`${update ? '已显式更新' : '通过'} ${rasterCases.length} 份原生自身回归基准（WARP）`);
}
try { run(); } catch (e) { console.error(e.message); process.exitCode = 1; }
