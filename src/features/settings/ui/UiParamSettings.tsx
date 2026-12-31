import { useEffect, useState } from "react";
import type { ApplicationPreferences } from "../../../contracts/settings";
import "./UiParamSettings.css";

/** 一行可编辑的界面参数：键与原生取值入口完全同形，空输入表示不设置。 */
interface UiParamRow {
    key: string; // 扁平 dotted-key，与主题 ui 段、本地覆盖同一格式。
    label: string;
    hint: string; // 默认值说明；默认来自外观/主题时写清来源。
    min: number;
    max: number;
    step: number;
    unit?: string;
}

/** 一组参数。 */
interface UiParamGroup {
    title: string;
    note?: string; // 分组说明。
    rows: UiParamRow[];
}

/**
 * 设置里保存的界面参数（与主题、本地覆盖同一条链路）。
 * 长度类优先级：调用处默认值 < 这里保存的设置值 < 主题 ui < 本地调参覆盖。
 * 字号项保存相对标准文本的有符号 DIP 差值（fontOffset）；显式差值取代角色默认差值，最终字号 = 标准字号 + 差值。
 */
const GROUPS: UiParamGroup[] = [
    {
        title: "全局（所有桌面卡片）",
        note: "单张卡片上做了单独设置时，以该卡片的键为准。",
        rows: [
            { key: "official.card.radius", label: "卡片圆角", hint: "跟随外观圆角", min: 0, max: 32, step: 1, unit: "DIP" },
            { key: "official.card.shadow.offsetY", label: "卡片投影偏移", hint: "默认 0", min: -64, max: 64, step: 1, unit: "DIP" },
            { key: "official.title.fontOffset", label: "卡片标题字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.title.fontWeight", label: "卡片标题字重", hint: "默认 650", min: 100, max: 900, step: 50 },
        ],
    },
    {
        title: "天气",
        rows: [
            { key: "official.weather.card.radius", label: "卡片圆角", hint: "默认 3", min: 0, max: 32, step: 1, unit: "DIP" },
            { key: "official.weather.title.fontOffset", label: "标题字号", hint: "相对标准文本（DIP）；默认 Δ−3（13→10）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.weather.summary.temp.fontOffset", label: "温度字号", hint: "相对标准文本（DIP）；默认 Δ+27（13→40）", min: -6, max: 46, step: 1, unit: "DIP 差值" },
            { key: "official.weather.summary.cond.fontOffset", label: "天况字号", hint: "相对标准文本（DIP）；默认 Δ−3（13→10）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.weather.summary.detail.fontOffset", label: "详情/底栏字号", hint: "相对标准文本（DIP）；默认 Δ−2（13→11）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.weather.hourly.time.fontOffset", label: "小时时间字号", hint: "相对标准文本（DIP）；默认 Δ−2（13→11）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.weather.hourly.temp.fontOffset", label: "小时温度字号", hint: "相对标准文本（DIP）；默认 Δ−3（13→10）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.weather.hourly.scrollbar.height", label: "小时滚动条粗细", hint: "默认 3", min: 1, max: 12, step: 1, unit: "DIP" },
            { key: "official.weather.hourly.scrollbar.thumbRadius", label: "滚动条滑块圆角", hint: "默认 8", min: 0, max: 8, step: 1, unit: "DIP" },
            { key: "official.weather.hourly.scrollbar.trackAlpha", label: "滚动条轨道透明度", hint: "默认 0（不画轨道）", min: 0, max: 1, step: 0.05 },
            { key: "official.weather.daily.date.fontOffset", label: "7 天日期字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.weather.daily.tempFontOffset", label: "7 天温度字号", hint: "相对标准文本（DIP）；默认 Δ−2（13→11）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.weather.daily.iconSize", label: "7 天图标尺寸", hint: "默认 16", min: 8, max: 48, step: 1, unit: "DIP" },
        ],
    },
    {
        title: "收集箱",
        rows: [
            { key: "official.collect-box.title.fontOffset", label: "标题字号", hint: "相对标准文本（DIP）；默认 Δ−3（13→10）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.collect-box.row.title.fontOffset", label: "条目标题字号", hint: "相对标准文本（DIP）；默认 Δ−1（13→12）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.collect-box.row.detail.fontOffset", label: "条目摘要字号", hint: "相对标准文本（DIP）；默认 Δ−2（13→11）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
        ],
    },
    {
        title: "音乐",
        rows: [
            { key: "official.music-control.card.shadow.offsetY", label: "卡片投影偏移", hint: "默认 0", min: -64, max: 64, step: 1, unit: "DIP" },
            { key: "official.music-control.title.fontOffset", label: "曲名字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "official.music-control.artist.fontOffset", label: "艺人与来源字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
        ],
    },
    {
        title: "时钟",
        rows: [
            { key: "official.local-clock.time.fontSize", label: "时间字号", hint: "默认 20", min: 8, max: 48, step: 1, unit: "DIP" },
            { key: "official.local-clock.time.fontWeight", label: "时间字重", hint: "默认 400", min: 100, max: 900, step: 50 },
        ],
    },
    {
        title: "菜单与浮层",
        rows: [
            { key: "menu.row.fontOffset", label: "菜单行字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "menu.window.radius", label: "菜单圆角", hint: "默认 6", min: 0, max: 16, step: 1, unit: "DIP" },
            { key: "preview.title.fontOffset", label: "预览标题字号", hint: "相对标准文本（DIP）；默认 Δ+5（13→18）", min: -2, max: 22, step: 1, unit: "DIP 差值" },
            { key: "preview.text.fontOffset", label: "预览正文字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -4, max: 14, step: 1, unit: "DIP 差值" },
            { key: "preview.code.fontOffset", label: "预览代码字号", hint: "相对标准文本（DIP）；默认 Δ−1（13→12）", min: -4, max: 14, step: 1, unit: "DIP 差值" },
            { key: "toast.text.fontOffset", label: "通知字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -4, max: 14, step: 1, unit: "DIP 差值" },
            { key: "toast.text.alpha", label: "通知文字透明度", hint: "默认 1", min: 0, max: 1, step: 0.05 },
        ],
    },
    {
        title: "浮岛",
        rows: [
            { key: "island.card.title.fontOffset", label: "卡片标题字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "island.card.plugin.fontOffset", label: "插件卡正文字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "island.card.message.fontOffset", label: "消息卡正文字号", hint: "相对标准文本（DIP）；默认 Δ−1（13→12）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "island.card.weather.tempFontOffset", label: "天气卡温度字号", hint: "相对标准文本（DIP）；默认 Δ+7（13→20），收起 Δ+5（13→18）", min: -2, max: 30, step: 1, unit: "DIP 差值" },
            { key: "island.card.weather.condFontOffset", label: "天气卡天况字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13），收起 Δ−1（13→12）", min: -4, max: 10, step: 1, unit: "DIP 差值" },
            { key: "island.card.weather.glyphSize", label: "天气卡图形尺寸", hint: "默认 28（收起 24）", min: 12, max: 48, step: 1, unit: "DIP" },
            { key: "island.card.weather.detailFontOffset", label: "天气卡详情字号", hint: "相对标准文本（DIP）；默认 Δ−2（13→11），收起 Δ−1（13→12）", min: -4, max: 6, step: 1, unit: "DIP 差值" },
            { key: "island.motion.expand.duration", label: "展开时长", hint: "默认 340", min: 60, max: 2000, step: 20, unit: "ms" },
            { key: "island.motion.collapse.duration", label: "收起时长", hint: "默认 240", min: 60, max: 2000, step: 20, unit: "ms" },
        ],
    },
    {
        title: "其他",
        rows: [
            { key: "fence.title.fontOffset", label: "围栏标题字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
            { key: "portal.title.fontOffset", label: "门户标题字号", hint: "相对标准文本（DIP）；默认 Δ0（13→13）", min: -6, max: 14, step: 1, unit: "DIP 差值" },
        ],
    },
];

/** 单项输入：空串表示不设置，失焦时按区间提交或回退。 */
const UiParamField = ({ row, value, disabled, onCommit }: { row: UiParamRow; value: number | undefined; disabled: boolean; onCommit: (key: string, value: number | undefined) => void }) => {
    const [draft, setDraft] = useState(value === undefined ? "" : String(value)); // 尚未提交的输入文本。
    useEffect(() => setDraft(value === undefined ? "" : String(value)), [value, disabled]); // 外部保存成功后回到权威值。
    return (
        <div className="settings__row">
            <span className="settings__row-title settings__row-title--inline">
                <label htmlFor={`ui-param-${row.key}`}>{row.label}</label>
                <span className="ui-params__hint">{row.hint}</span>
            </span>
            <span className="ui-params__field">
                <input
                    id={`ui-param-${row.key}`}
                    className="appearance-settings__number"
                    type="number"
                    min={row.min}
                    max={row.max}
                    step={row.step}
                    value={draft}
                    placeholder="默认"
                    disabled={disabled}
                    onChange={(event) => setDraft(event.currentTarget.value)}
                    onBlur={(event) => {
                        const text = event.currentTarget.value.trim(); // 空输入表示回到默认/主题值。
                        if (text === "") {
                            onCommit(row.key, undefined);
                            return;
                        }
                        const parsed = event.currentTarget.valueAsNumber;
                        if (Number.isFinite(parsed) && parsed >= row.min && parsed <= row.max) onCommit(row.key, parsed);
                        else setDraft(value === undefined ? "" : String(value));
                    }}
                    onKeyDown={(event) => {
                        if (event.key === "Enter") event.currentTarget.blur();
                    }}
                />
                {row.unit ? <span className="ui-params__unit">{row.unit}</span> : null}
            </span>
        </div>
    );
};

/** 卡片与元素参数页：写入偏好的 `uiParams`，与主题 ui、本地覆盖共用一条取值链路。 */
export const UiParamSettings = ({ preferences, disabled, onPreferences }: { preferences?: ApplicationPreferences; disabled: boolean; onPreferences: (patch: Partial<ApplicationPreferences>) => void }) => {
    const values = preferences?.uiParams ?? {}; // 当前设置层。
    const commit = (key: string, value: number | undefined) => {
        const next = { ...values }; // 不修改原对象，交给父页统一保存。
        if (value === undefined) delete next[key];
        else next[key] = value;
        onPreferences({ uiParams: next });
    };
    return (
        <div className="settings__rows settings__groups">
            <p className="settings__status">这里保存的值会覆盖内置默认，主题声明的 ui 再覆盖它；开发期本地调参覆盖优先级最高，只在带 --tuning 启动时生效。</p>
            <p className="settings__status">字号项填的是相对标准文本的有符号 DIP 差值（fontOffset），不是最终字号：最终字号 = 外观标准字号 + 差值，并夹在角色允许范围内。留空使用角色默认差值（13px 基线）；填写的差值取代默认差值，不与它相加。</p>
            {GROUPS.map((group) => (
                <section className="settings__group" key={group.title} aria-label={group.title}>
                    <h2 className="settings__group-title">{group.title}</h2>
                    {group.note ? <p className="settings__status">{group.note}</p> : null}
                    {group.rows.map((row) => (
                        <UiParamField key={row.key} row={row} value={values[row.key]} disabled={disabled} onCommit={commit} />
                    ))}
                </section>
            ))}
        </div>
    );
};
