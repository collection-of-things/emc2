import { mailLink, mailStyle, parseMailContent, privateMailLink, type MailContentNode } from "../shared/mail-content.js";
import { applyPrivacyWords, collectPrivateNames, learnedOwnerNames, PRIVACY_MASK, redactAddress, redactPrivateText, redactSenderName, scopedMessageNames, segmentPrivateParts, type MailPrivacyInput, type PrivacyAccount, type PrivacyWords } from "../shared/privacy.js";
import { imageSource, type Mail } from "../shared/types.js";

type NativeNode =
  | { kind: "text"; text: string }
  | { kind: "element"; tag: string; children: NativeNode[]; href?: string; bold?: boolean; italic?: boolean }
  | { kind: "image"; source?: string; alt: string; width?: number; height?: number; tiny: boolean };

const blockTags = new Set("div p br hr h1 h2 h3 h4 h5 h6 blockquote pre ul ol li table tr td th caption center".split(" "));
const nativeDepthLimit = 48;

function contentParts(nodes: readonly MailContentNode[], parts: string[], depth = 0): boolean {
  if (depth > nativeDepthLimit) return false;
  for (const node of nodes) {
    if (typeof node === "string") parts.push(node);
    else {
      if (!contentParts(node.children, parts, depth + 1)) return false;
      if (blockTags.has(node.tag)) parts.push("\n");
    }
  }
  return true;
}

function imageDimension(value: string | number | undefined): number | undefined {
  if (typeof value !== "string" || !/^\d+(?:\.\d+)?px$/.test(value)) return;
  return parseFloat(value);
}

export function formattedMailText(html: string): string {
  const nodes = parseMailContent(html);
  const parts: string[] = [];
  return nodes && contentParts(nodes, parts) ? parts.join("").trim() : "";
}

export function nativeReader(mail: Mail, options: {
  privacy: boolean;
  images: boolean;
  accounts?: readonly PrivacyAccount[];
  summaries?: readonly MailPrivacyInput[];
  words?: PrivacyWords;
}) {
  const { privacy, images, accounts = [], summaries = [], words } = options;
  const names = privacy ? scopedMessageNames(
    applyPrivacyWords([...collectPrivateNames(accounts), ...learnedOwnerNames(accounts, summaries)], words),
    accounts, [mail], words?.visible,
  ) : [];
  const redact = (text: string) => privacy ? redactPrivateText(text, names) : text;
  const permitsUrl = (raw: string, normalized: string) => !privacy ||
    (!privateMailLink(raw, redact) && !privateMailLink(normalized, redact));
  const tinySources = new Set<string>();
  const image = (raw: string, alt: string, style: Record<string, string | number>): Extract<NativeNode, { kind: "image" }> => {
    const source = imageSource(raw);
    const width = imageDimension(style.width), height = imageDimension(style.height);
    const tiny = (width ?? Infinity) <= 2 || (height ?? Infinity) <= 2;
    if (source && tiny) tinySources.add(source);
    return { kind: "image", source: source && images && !tiny && permitsUrl(raw, source) ? source : undefined,
      alt: redact(alt).slice(0, 500), width, height, tiny };
  };
  const nodes = parseMailContent(mail.html ?? "");
  const parts: string[] = [];
  const withinDepth = !!nodes && contentParts(nodes, parts);
  const privateParts = privacy && withinDepth ? segmentPrivateParts(parts, names) : undefined;
  let index = 0;
  let hasImage = false;
  const convert = (node: MailContentNode): NativeNode => {
    if (typeof node === "string") {
      const segments = privateParts?.[index++];
      return { kind: "text", text: segments?.map(part => part.kind === "text" ? part.text : PRIVACY_MASK).join("") ?? node };
    }
    const { tag, attributes: a } = node;
    const style = mailStyle(a.style || "");
    const children = node.children.map(convert);
    if (blockTags.has(tag)) index++;
    if (tag === "img") {
      const model = image(a.src || "", a.alt || "", {
        ...mailStyle([a.width && `width:${/^\d+$/.test(a.width) ? a.width + "px" : a.width}`,
          a.height && `height:${/^\d+$/.test(a.height) ? a.height + "px" : a.height}`].filter(Boolean).join(";")),
        ...style,
      });
      hasImage ||= !model.tiny && !!imageSource(a.src || "");
      return model;
    }
    const href = tag === "a" ? mailLink(a.href || "") : null;
    return { kind: "element", tag, children, href: href && permitsUrl(a.href, href) ? href : undefined,
      bold: style.fontWeight === "bold" || /^[6-9]00$/.test(String(style.fontWeight)) || undefined,
      italic: style.fontStyle === "italic" || style.fontStyle === "oblique" || undefined };
  };
  const converted = nodes && withinDepth ? nodes.map(convert) : [];
  const formatted = withinDepth && (parts.some(part => part.trim()) || hasImage);
  return {
    subject: redact(mail.subject),
    sender: privacy ? redactSenderName(mail.sender, names) : mail.sender,
    address: privacy ? redactAddress(mail.address, names) : mail.address,
    text: formatted ? "" : redact(mail.body || "This email has no plain-text body."),
    nodes: formatted ? converted : [],
    images: formatted ? [] : (mail.images || []).flatMap(item => {
      const source = imageSource(item.src);
      return source && !tinySources.has(source) ? [image(item.src, item.alt, {})] : [];
    }),
  };
}
