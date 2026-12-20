import type { ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";

function isSafeUrl(raw: string): boolean {
  const trimmed = raw.trim();
  try {
    const parsed = new URL(trimmed);
    return (
      parsed.protocol === "http:" ||
      parsed.protocol === "https:" ||
      parsed.protocol === "mailto:"
    );
  } catch {
    return false;
  }
}

function handleLinkClick(url: string) {
  openUrl(url).catch(() => {});
}

function renderInline(text: string, keyPrefix: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let i = 0;
  let buf = "";
  let keyIdx = 0;

  const flush = () => {
    if (buf.length > 0) {
      nodes.push(buf);
      buf = "";
    }
  };

  while (i < text.length) {
    const ch = text[i];

    // Escaped character
    if (ch === "\\" && i + 1 < text.length) {
      const next = text[i + 1];
      if ("\\`*_{}[]()#+-.!~|".includes(next)) {
        buf += next;
        i += 2;
        continue;
      }
    }

    // Inline code (handles matching backtick runs)
    if (ch === "`") {
      let tickLen = 0;
      while (i + tickLen < text.length && text[i + tickLen] === "`") {
        tickLen++;
      }
      const fence = "`".repeat(tickLen);
      const end = text.indexOf(fence, i + tickLen);
      if (end !== -1) {
        flush();
        const code = text.slice(i + tickLen, end);
        nodes.push(
          <code key={`${keyPrefix}-c${keyIdx++}`} className="md-inline-code">
            {code}
          </code>,
        );
        i = end + tickLen;
        continue;
      }
      // Unclosed backtick (e.g. from truncation) -> literal text
      buf += fence;
      i += tickLen;
      continue;
    }

    // Link [label](url)
    if (ch === "[") {
      const closeBracket = text.indexOf("]", i + 1);
      if (closeBracket !== -1 && text[closeBracket + 1] === "(") {
        const closeParen = text.indexOf(")", closeBracket + 2);
        if (closeParen !== -1) {
          const label = text.slice(i + 1, closeBracket);
          const url = text.slice(closeBracket + 2, closeParen).trim();
          if (isSafeUrl(url)) {
            flush();
            nodes.push(
              <a
                key={`${keyPrefix}-a${keyIdx++}`}
                href={url}
                className="md-link"
                title={url}
                onClick={(e) => {
                  e.preventDefault();
                  handleLinkClick(url);
                }}
              >
                {renderInline(label, `${keyPrefix}-a${keyIdx}`)}
              </a>,
            );
            i = closeParen + 1;
            continue;
          }
        }
      }
    }

    // Bold + italic (***...*** or ___...___)
    if (text.startsWith("***", i) || text.startsWith("___", i)) {
      const marker = text.slice(i, i + 3);
      const end = text.indexOf(marker, i + 3);
      if (end !== -1 && end > i + 3) {
        flush();
        const inner = text.slice(i + 3, end);
        const k = `${keyPrefix}-bi${keyIdx++}`;
        nodes.push(
          <strong key={k}>
            <em>{renderInline(inner, k)}</em>
          </strong>,
        );
        i = end + 3;
        continue;
      }
    }

    // Bold (**...** or __...__)
    if (text.startsWith("**", i) || text.startsWith("__", i)) {
      const marker = text.slice(i, i + 2);
      const end = text.indexOf(marker, i + 2);
      if (end !== -1 && end > i + 2) {
        flush();
        const inner = text.slice(i + 2, end);
        const k = `${keyPrefix}-b${keyIdx++}`;
        nodes.push(<strong key={k}>{renderInline(inner, k)}</strong>);
        i = end + 2;
        continue;
      }
    }

    // Strikethrough (~~...~~)
    if (text.startsWith("~~", i)) {
      const end = text.indexOf("~~", i + 2);
      if (end !== -1 && end > i + 2) {
        flush();
        const inner = text.slice(i + 2, end);
        const k = `${keyPrefix}-s${keyIdx++}`;
        nodes.push(<del key={k}>{renderInline(inner, k)}</del>);
        i = end + 2;
        continue;
      }
    }

    // Italic (*...* or _..._)
    if (ch === "*" || ch === "_") {
      const prev = i > 0 ? text[i - 1] : " ";
      const next = i + 1 < text.length ? text[i + 1] : " ";
      const isWordChar = (c: string) => /[a-zA-Z0-9]/.test(c);
      const canOpen =
        next !== " " && next !== "\t" && (ch === "*" || !isWordChar(prev));

      if (canOpen) {
        let end = text.indexOf(ch, i + 1);
        while (end !== -1) {
          const beforeEnd = text[end - 1];
          const afterEnd = end + 1 < text.length ? text[end + 1] : " ";
          const isDouble = text[end + 1] === ch;
          const canClose =
            beforeEnd !== " " &&
            beforeEnd !== "\t" &&
            !isDouble &&
            (ch === "*" || !isWordChar(afterEnd));
          if (canClose && end > i + 1) {
            break;
          }
          end = text.indexOf(ch, end + 1);
        }
        if (end !== -1 && end > i + 1) {
          flush();
          const inner = text.slice(i + 1, end);
          const k = `${keyPrefix}-i${keyIdx++}`;
          nodes.push(<em key={k}>{renderInline(inner, k)}</em>);
          i = end + 1;
          continue;
        }
      }
    }

    buf += ch;
    i++;
  }

  flush();
  return nodes;
}

function isHorizontalRule(line: string): boolean {
  const trimmed = line.trim();
  return (
    /^(-[ \t]*){3,}$/.test(trimmed) ||
    /^(\*[ \t]*){3,}$/.test(trimmed) ||
    /^(_[ \t]*){3,}$/.test(trimmed)
  );
}

function parseFenceStart(line: string): { char: string; len: number; lang: string } | null {
  const match = line.match(/^[ ]{0,3}(`{3,}|~{3,})(.*)$/);
  if (!match) return null;
  const marker = match[1];
  const lang = match[2].trim().split(/\s+/)[0] || "";
  return { char: marker[0], len: marker.length, lang };
}

function isFenceEnd(line: string, char: string, minLen: number): boolean {
  const trimmed = line.trim();
  if (trimmed.length < minLen) return false;
  for (let i = 0; i < trimmed.length; i++) {
    if (trimmed[i] !== char) return false;
  }
  return true;
}

interface ListItem {
  indent: number;
  ordered: boolean;
  text: string;
  checked?: boolean;
}

function parseListItem(line: string): ListItem | null {
  const ulMatch = line.match(/^([ ]*)([-*+])[ \t]+(.*)$/);
  if (ulMatch) {
    let text = ulMatch[3];
    let checked: boolean | undefined;
    const taskMatch = text.match(/^\[([ xX])\][ \t]+(.*)$/);
    if (taskMatch) {
      checked = taskMatch[1].toLowerCase() === "x";
      text = taskMatch[2];
    }
    return { indent: ulMatch[1].length, ordered: false, text, checked };
  }
  const olMatch = line.match(/^([ ]*)\d+\.[ \t]+(.*)$/);
  if (olMatch) {
    return { indent: olMatch[1].length, ordered: true, text: olMatch[2] };
  }
  return null;
}

function renderListItems(items: ListItem[], keyPrefix: string): ReactNode {
  const rootOrdered = items[0].ordered;
  const children: ReactNode[] = [];
  let i = 0;

  while (i < items.length) {
    const item = items[i];
    const baseIndent = items[0].indent;
    const subItems: ListItem[] = [];
    let j = i + 1;
    while (j < items.length && items[j].indent > baseIndent) {
      subItems.push(items[j]);
      j++;
    }
    const itemKey = `${keyPrefix}-li${i}`;
    children.push(
      <li key={itemKey} className={item.checked !== undefined ? "md-task-item" : undefined}>
        {item.checked !== undefined && (
          <input
            type="checkbox"
            className="md-checkbox"
            checked={item.checked}
            readOnly
            tabIndex={-1}
          />
        )}
        <span>{renderInline(item.text, itemKey)}</span>
        {subItems.length > 0 && renderListItems(subItems, `${itemKey}-sub`)}
      </li>,
    );
    i = j;
  }

  return rootOrdered ? (
    <ol key={keyPrefix} className="md-list md-list--ordered">
      {children}
    </ol>
  ) : (
    <ul key={keyPrefix} className="md-list md-list--unordered">
      {children}
    </ul>
  );
}

function isBlockStart(line: string): boolean {
  return (
    parseFenceStart(line) !== null ||
    /^[ ]{0,3}#{1,6}[ \t]+/.test(line) ||
    isHorizontalRule(line) ||
    /^[ ]{0,3}>/.test(line) ||
    parseListItem(line) !== null
  );
}

function renderBlocks(text: string, keyPrefix: string): ReactNode[] {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;
  let blockIdx = 0;

  while (i < lines.length) {
    const line = lines[i];

    // Skip blank lines
    if (line.trim() === "") {
      i++;
      continue;
    }

    // Fenced code block (gracefully handles unclosed fences from truncation)
    const fence = parseFenceStart(line);
    if (fence) {
      const codeLines: string[] = [];
      i++;
      while (i < lines.length && !isFenceEnd(lines[i], fence.char, fence.len)) {
        codeLines.push(lines[i]);
        i++;
      }
      if (i < lines.length) {
        i++; // consume closing fence
      }
      blocks.push(
        <pre key={`${keyPrefix}-pre${blockIdx++}`} className="md-code-block">
          <code data-lang={fence.lang || undefined}>{codeLines.join("\n")}</code>
        </pre>,
      );
      continue;
    }

    // Heading
    const headingMatch = line.match(/^[ ]{0,3}(#{1,6})[ \t]+(.*)$/);
    if (headingMatch) {
      const level = headingMatch[1].length;
      const content = headingMatch[2].replace(/[ \t]+#+[ \t]*$/, "");
      const k = `${keyPrefix}-h${blockIdx++}`;
      const inner = renderInline(content, k);
      const className = `md-heading md-heading--${level}`;
      if (level === 1) blocks.push(<h1 key={k} className={className}>{inner}</h1>);
      else if (level === 2) blocks.push(<h2 key={k} className={className}>{inner}</h2>);
      else if (level === 3) blocks.push(<h3 key={k} className={className}>{inner}</h3>);
      else if (level === 4) blocks.push(<h4 key={k} className={className}>{inner}</h4>);
      else if (level === 5) blocks.push(<h5 key={k} className={className}>{inner}</h5>);
      else blocks.push(<h6 key={k} className={className}>{inner}</h6>);
      i++;
      continue;
    }

    // Horizontal rule
    if (isHorizontalRule(line)) {
      blocks.push(<hr key={`${keyPrefix}-hr${blockIdx++}`} className="md-hr" />);
      i++;
      continue;
    }

    // Blockquote
    if (/^[ ]{0,3}>/.test(line)) {
      const quoteLines: string[] = [];
      while (i < lines.length && /^[ ]{0,3}>/.test(lines[i])) {
        quoteLines.push(lines[i].replace(/^[ ]{0,3}>[ ]?/, ""));
        i++;
      }
      const k = `${keyPrefix}-bq${blockIdx++}`;
      blocks.push(
        <blockquote key={k} className="md-blockquote">
          {renderBlocks(quoteLines.join("\n"), k)}
        </blockquote>,
      );
      continue;
    }

    // List (ordered or unordered, with simple nesting)
    const firstItem = parseListItem(line);
    if (firstItem) {
      const items: ListItem[] = [firstItem];
      i++;
      while (i < lines.length) {
        const nextItem = parseListItem(lines[i]);
        if (!nextItem) break;
        // Split consecutive top-level lists if their marker type flips
        if (nextItem.indent === firstItem.indent && nextItem.ordered !== firstItem.ordered) {
          break;
        }
        items.push(nextItem);
        i++;
      }
      blocks.push(renderListItems(items, `${keyPrefix}-list${blockIdx++}`));
      continue;
    }

    // Paragraph (preserve soft line breaks)
    const paraLines: string[] = [];
    while (i < lines.length && lines[i].trim() !== "" && !isBlockStart(lines[i])) {
      paraLines.push(lines[i]);
      i++;
    }
    const k = `${keyPrefix}-p${blockIdx++}`;
    const paraContent: ReactNode[] = [];
    paraLines.forEach((pLine, idx) => {
      if (idx > 0) paraContent.push(<br key={`${k}-br${idx}`} />);
      paraContent.push(...renderInline(pLine, `${k}-l${idx}`));
    });
    blocks.push(
      <p key={k} className="md-paragraph">
        {paraContent}
      </p>,
    );
  }

  return blocks;
}

export function Markdown({ text }: { text: string }) {
  return <div className="markdown">{renderBlocks(text, "md")}</div>;
}
