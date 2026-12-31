import { createContext, useContext, useEffect, useState, type ReactNode } from "react";
import Markdown from "markdown-to-jsx"; // 已有依赖；这里只做只读 Markdown 展示。

import { commandErrorMessage, openReadmeLink, readPluginReadmeImage } from "../../../bridge/pluginScripts";
import { publishMessage } from "../../notifications/messageNotification";

/** 只读文档允许交给系统打开的协议，与后端 open_collect_link 的白名单一致。 */
const README_LINK_SCHEMES = new Set(["http:", "https:", "mailto:"]);
const PluginReadmePluginId = createContext<string | undefined>(undefined);

/** 插件 README 中的相对引用只作为文本展示，外链才返回可打开的绝对地址。 */
export const readmeExternalLink = (href: string | undefined): string | null => {
    if (!href || /[\u0000-\u001f\u007f]/.test(href)) return null; // 控制字符交给后端也会被拒绝。
    try {
        const parsed = new URL(href);
        return README_LINK_SCHEMES.has(parsed.protocol) ? parsed.toString() : null;
    } catch {
        return null; // 相对路径、页内锚点或缺少基准地址的链接。
    }
};

/** 只把插件内的相对图片路径交给宿主读取；外链、绝对路径、锚点与查询串都不读取本地文件。 */
export const readmeLocalImageReference = (src: string | undefined): string | null => {
    const value = src?.trim();
    if (!value || /[\u0000-\u001f\u007f]/.test(value)) return null;
    if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(value) || value.startsWith("//") || value.startsWith("/") || value.startsWith("#")) return null;
    if (value.includes("?") || value.includes("#")) return null;
    return value;
};

/** README 的一级标题与插件名相同时去掉，避免和详情页标题重复；其余内容保持原样。 */
export const stripDuplicateReadmeTitle = (markdown: string, pluginName: string): string => {
    const text = markdown.replace(/^\uFEFF/, "").replace(/^\s+/, ""); // 去掉 BOM 与开头空白。
    const lineEnd = text.indexOf("\n");
    const firstLine = (lineEnd === -1 ? text : text.slice(0, lineEnd)).trimEnd();
    const heading = /^#\s+(.+?)(?:\s+#+)?\s*$/.exec(firstLine)?.[1]?.trim();
    if (heading !== pluginName.trim()) return text;
    return lineEnd === -1 ? "" : text.slice(lineEnd + 1).replace(/^\s+/, "");
};

/** 外链走系统默认程序，相对链接只显示原文提示，不在设置窗口内导航。 */
const ReadmeLink = ({ href, children }: { href?: string; children?: ReactNode }) => {
    const target = readmeExternalLink(href);
    if (!target) {
        return (
            <span className="plugin-readme__relative-link" title="相对路径链接，不在设置窗口中打开">
                {children}
            </span>
        );
    }
    return (
        <a
            href={target}
            onClick={(event) => {
                event.preventDefault();
                void openReadmeLink(target).catch((error: unknown) =>
                    publishMessage({ type: "error", content: commandErrorMessage(error), source: "plugin-readme" }),
                );
            }}
        >
            {children}
        </a>
    );
};

/** README 相对图片经宿主读取后显示；加载中、缺失、超限或不支持的外链只显示替代文字。 */
const ReadmeImage = ({ src, alt, title }: { src?: string; alt?: string; title?: string }) => {
    const pluginId = useContext(PluginReadmePluginId);
    const label = alt ? `：${alt}` : "";
    const [image, setImage] = useState<{ kind: "placeholder"; text: string; title?: string } | { kind: "ready"; src: string }>({
        kind: "placeholder",
        text: `[图片${label}]`,
    });
    useEffect(() => {
        const reference = readmeLocalImageReference(src);
        if (!pluginId || !reference) {
            setImage({ kind: "placeholder", text: `[图片${label}]` });
            return;
        }
        let cancelled = false;
        setImage({ kind: "placeholder", text: `[图片加载中${label}]` });
        void readPluginReadmeImage(pluginId, reference)
            .then((dataUrl) => {
                if (cancelled) return;
                setImage(dataUrl ? { kind: "ready", src: dataUrl } : { kind: "placeholder", text: `[图片不可用${label}]` });
            })
            .catch((error: unknown) => {
                if (cancelled) return;
                setImage({ kind: "placeholder", text: `[图片不可用${label}]`, title: commandErrorMessage(error) });
            });
        return () => {
            cancelled = true;
        };
    }, [pluginId, src, label]);
    if (image.kind === "ready") {
        return <img className="plugin-readme__image" src={image.src} alt={alt ?? ""} title={title} decoding="async" />;
    }
    return (
        <span className="plugin-readme__image-placeholder" role="img" aria-label={alt || "图片"} title={image.title}>
            {image.text}
        </span>
    );
};

const markdownOptions = {
    disableParsingRawHTML: true, // 原始 HTML 仅按文本显示。
    forceBlock: true, // 统一输出块级包装，便于正文排版。
    overrides: {
        a: { component: ReadmeLink },
        img: { component: ReadmeImage },
    },
};

/** 插件说明文档：禁用原始 HTML，外链交给系统，相对图片从插件目录安全读取。 */
export const PluginReadme = ({ markdown, pluginName, pluginId }: { markdown: string; pluginName: string; pluginId: string }) => (
    <PluginReadmePluginId.Provider value={pluginId}>
        <article className="plugin-readme" aria-label={`${pluginName} 说明文档`}>
            <Markdown options={markdownOptions}>{stripDuplicateReadmeTitle(markdown, pluginName)}</Markdown>
        </article>
    </PluginReadmePluginId.Provider>
);
