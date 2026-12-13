// A template placeholder: {{name}}, where the name is written in the document's
// own script. A Latin-only name would leave {{계약명}} unrecognised — neither
// filled nor reported as unresolved, so it would ship as written.
export const TEMPLATE_TOKEN_SOURCE = '\\{\\{\\s*([\\p{L}\\p{N}_.-]+)\\s*\\}\\}';

// One sectPr element and nothing past it. A document with section breaks
// carries a sectPr inside each break paragraph as well, and a pattern allowed
// to run across them reads the first of those as the document's own — which
// puts appended content inside that paragraph.
export const SECTION_PROPERTIES_SOURCE = '<w:sectPr(?:\\s[^>]*)?(?:\\/>|>(?:(?!<w:sectPr)[\\s\\S])*?<\\/w:sectPr>)';

export const TRAILING_SECTION_PATTERN = new RegExp(`${SECTION_PROPERTIES_SOURCE}\\s*$`);

// One Word run, its opening tag, and the run properties that may lead its
// content: the grammar every run-level read and edit cuts on. The run itself
// is a source string, so each walk gets a pattern with its own lastIndex.
export const WORD_RUN_SOURCE = '<w:r(?:\\s[^>]*)?>[\\s\\S]*?<\\/w:r>';
export const WORD_RUN_OPEN = /^<w:r(?:\s[^>]*)?>/;
export const WORD_RUN_PROPERTIES = /^\s*(?:<w:rPr(?:\s[^>]*)?>[\s\S]*?<\/w:rPr>|<w:rPr\/>)/;

export const OOXML_REQUIRED = {
  docx: ['[Content_Types].xml', 'word/document.xml'],
  xlsx: ['[Content_Types].xml', 'xl/workbook.xml'],
  pptx: ['[Content_Types].xml', 'ppt/presentation.xml'],
};

export const WORD_MAIN_NS = 'http://schemas.openxmlformats.org/wordprocessingml/2006/main';

export const SPREADSHEET_MAIN = 'http://schemas.openxmlformats.org/spreadsheetml/2006/main';

export const SPREADSHEET_DRAWING_NS = 'http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing';

export const DRAWING_MAIN_NS = 'http://schemas.openxmlformats.org/drawingml/2006/main';

export const OFFICE_RELATIONSHIP_BASE = 'http://schemas.openxmlformats.org/officeDocument/2006/relationships';

export function xmlDecode(value = '') {
  const text = String(value);
  let amp = text.indexOf('&');
  if (amp === -1) return text;
  let out = '';
  let last = 0;
  const len = text.length;
  while (amp !== -1) {
    const semi = text.indexOf(';', amp + 1);
    if (semi !== -1 && semi - amp <= 12) {
      let decoded = null;
      const bodyLen = semi - amp - 1;
      if (bodyLen >= 2 && text.charCodeAt(amp + 1) === 35) {
        // Numeric character reference: &#...; or &#x...;
        const c2 = text.charCodeAt(amp + 2);
        if (c2 === 120 || c2 === 88) {
          // hex: &#x...;
          let cp = 0;
          let valid = bodyLen > 2;
          for (let j = amp + 3; j < semi; j += 1) {
            const code = text.charCodeAt(j);
            let digit;
            if (code >= 48 && code <= 57) digit = code - 48;
            else if (code >= 65 && code <= 70) digit = code - 55;
            else if (code >= 97 && code <= 102) digit = code - 87;
            else {
              valid = false;
              break;
            }
            cp = cp * 16 + digit;
            if (cp > 0x10ffff) {
              valid = false;
              break;
            }
          }
          if (valid) decoded = String.fromCodePoint(cp);
        } else {
          // decimal: &#...;
          let cp = 0;
          let valid = true;
          for (let j = amp + 2; j < semi; j += 1) {
            const code = text.charCodeAt(j);
            if (code < 48 || code > 57) {
              valid = false;
              break;
            }
            cp = cp * 10 + (code - 48);
            if (cp > 0x10ffff) {
              valid = false;
              break;
            }
          }
          if (valid) decoded = String.fromCodePoint(cp);
        }
      } else if (bodyLen === 2) {
        const c1 = text.charCodeAt(amp + 1);
        const c2 = text.charCodeAt(amp + 2);
        if (c1 === 108 && c2 === 116) decoded = '<'; // lt
        else if (c1 === 103 && c2 === 116) decoded = '>'; // gt
      } else if (bodyLen === 3) {
        if (text.startsWith('amp', amp + 1)) decoded = '&';
      } else if (bodyLen === 4) {
        if (text.startsWith('quot', amp + 1)) decoded = '"';
        else if (text.startsWith('apos', amp + 1)) decoded = "'";
      }
      if (decoded !== null) {
        if (amp > last) out += text.slice(last, amp);
        out += decoded;
        last = semi + 1;
        amp = text.indexOf('&', last);
        continue;
      }
    }
    amp = text.indexOf('&', amp + 1);
  }
  if (last === 0) return text;
  return last < len ? out + text.slice(last) : out;
}

export function xmlEncode(value = '') {
  const text = String(value);
  let out = '';
  let last = 0;
  for (let i = 0; i < text.length; i += 1) {
    let entity;
    switch (text.charCodeAt(i)) {
      case 38:
        entity = '&amp;';
        break;
      case 60:
        entity = '&lt;';
        break;
      case 62:
        entity = '&gt;';
        break;
      case 34:
        entity = '&quot;';
        break;
      case 39:
        entity = '&apos;';
        break;
      default:
        continue;
    }
    if (i > last) out += text.slice(last, i);
    out += entity;
    last = i + 1;
  }
  if (last === 0) return text;
  return last < text.length ? out + text.slice(last) : out;
}

export function tagPattern(tag) {
  return tag.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

const TEXT_NODE_REGEX_CACHE = new Map();
// WHY: OOXML uses a small fixed set of text tags (`w:t`, `a:t`, `t`); bounding at 64 prevents unbounded growth.
const MAX_TEXT_NODE_REGEX_CACHE = 64;

function textNodeRegex(tag) {
  let regex = TEXT_NODE_REGEX_CACHE.get(tag);
  if (!regex) {
    const escaped = tagPattern(tag);
    // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
    regex = new RegExp(`<${escaped}(\\s[^>]*)?>([\\s\\S]*?)</${escaped}>`, 'g');
    if (TEXT_NODE_REGEX_CACHE.size >= MAX_TEXT_NODE_REGEX_CACHE) TEXT_NODE_REGEX_CACHE.clear();
    TEXT_NODE_REGEX_CACHE.set(tag, regex);
  }
  regex.lastIndex = 0;
  return regex;
}

export function textNodes(xml, tag) {
  const regex = textNodeRegex(tag);
  const nodes = [];
  for (let match = regex.exec(xml); match; match = regex.exec(xml)) {
    nodes.push({
      start: match.index,
      end: regex.lastIndex,
      attrs: match[1] || '',
      text: xmlDecode(match[2]),
    });
  }
  return nodes;
}

function spacePreserved(attrs, text) {
  return /^\s|\s$/.test(text) && !/\bxml:space=/.test(attrs) ? `${attrs} xml:space="preserve"` : attrs;
}

export function rebuildTextNodes(xml, tag, nodes) {
  let cursor = 0;
  const chunks = [];
  for (const node of nodes) {
    chunks.push(xml.slice(cursor, node.start));
    chunks.push(`<${tag}${spacePreserved(node.attrs, node.text)}>${xmlEncode(node.text)}</${tag}>`);
    cursor = node.end;
  }
  chunks.push(xml.slice(cursor));
  return chunks.join('');
}

function nodeAtOffset(nodes, starts, offset, usePreviousAtBoundary = false) {
  const count = nodes.length;
  if (count === 0) return null;
  let low = 0;
  let high = count;
  if (usePreviousAtBoundary && offset > 0) {
    // First index with starts[index + 1] >= offset (guarantees starts[index] < offset <= starts[index + 1]).
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (starts[mid + 1] < offset) low = mid + 1;
      else high = mid;
    }
  } else {
    // First index with starts[index + 1] > offset.
    while (low < high) {
      const mid = (low + high) >>> 1;
      if (starts[mid + 1] <= offset) low = mid + 1;
      else high = mid;
    }
  }
  if (low < count) {
    return { index: low, offset: Math.max(0, offset - starts[low]) };
  }
  return { index: count - 1, offset: nodes[count - 1].text.length };
}

export function replaceAcrossRuns(xml, tag, find, replacement) {
  if (!find) throw new Error('replace_text requires non-empty find');
  const nodes = textNodes(xml, tag);
  if (!nodes.length) return { xml, count: 0 };
  const starts = new Int32Array(nodes.length + 1);
  for (let index = 0; index < nodes.length; index += 1) {
    starts[index + 1] = starts[index] + nodes[index].text.length;
  }
  const joined = nodes.map((node) => node.text).join('');
  const occurrences = [];
  let cursor = 0;
  while (cursor <= joined.length - find.length) {
    const index = joined.indexOf(find, cursor);
    if (index < 0) break;
    occurrences.push(index);
    cursor = index + Math.max(1, find.length);
  }
  for (let occurrence = occurrences.length - 1; occurrence >= 0; occurrence -= 1) {
    const start = nodeAtOffset(nodes, starts, occurrences[occurrence]);
    const end = nodeAtOffset(nodes, starts, occurrences[occurrence] + find.length, true);
    if (!start || !end) continue;
    if (start.index === end.index) {
      const source = nodes[start.index].text;
      nodes[start.index].text = `${source.slice(0, start.offset)}${replacement}${source.slice(end.offset)}`;
      continue;
    }
    const first = nodes[start.index];
    const last = nodes[end.index];
    first.text = `${first.text.slice(0, start.offset)}${replacement}`;
    for (let index = start.index + 1; index < end.index; index += 1) nodes[index].text = '';
    last.text = last.text.slice(end.offset);
  }
  return { xml: rebuildTextNodes(xml, tag, nodes), count: occurrences.length };
}

function paragraphTokens(source, tokenPattern) {
  return [...source.matchAll(tokenPattern)].map((match) => ({
    start: match.index,
    end: match.index + match[0].length,
    raw: match[0],
    isBreak: match[2] === undefined,
    attrs: match[1] || '',
    text: match[2] === undefined ? '\n' : xmlDecode(match[2]),
    removed: false,
  }));
}

function tokenAt(tokens, offset) {
  let position = 0;
  for (let index = 0; index < tokens.length; index += 1) {
    if (offset < position + tokens[index].text.length) return { index, offset: offset - position };
    position += tokens[index].text.length;
  }
  return { index: tokens.length - 1, offset: tokens.at(-1).text.length };
}

function replaceTokenMatches(tokens, matches, replacement) {
  for (const match of [...matches].reverse()) {
    const first = tokenAt(tokens, match.index);
    const last = tokenAt(tokens, match.index + match[0].length - 1);
    for (let index = first.index; index <= last.index; index += 1) {
      const token = tokens[index];
      if (token.isBreak) {
        token.removed = true;
        continue;
      }
      const from = index === first.index ? first.offset : 0;
      const to = index === last.index ? last.offset + 1 : token.text.length;
      token.text = `${token.text.slice(0, from)}${index === first.index ? replacement : ''}${token.text.slice(to)}`;
    }
    if (tokens[first.index].isBreak) {
      const host = tokens.slice(first.index).find((token) => !token.isBreak);
      if (host) host.text = `${replacement}${host.text}`;
    }
  }
}

function renderParagraphTokens(source, tokens, run) {
  let rebuilt = '';
  let cursor = 0;
  for (const token of tokens) {
    rebuilt += source.slice(cursor, token.start);
    if (!token.removed) {
      rebuilt += token.isBreak
        ? token.raw
        : `<${run}${spacePreserved(token.attrs, token.text)}>${xmlEncode(token.text)}</${run}>`;
    }
    cursor = token.end;
  }
  return rebuilt + source.slice(cursor);
}

// replace_text on a slide, paragraph by paragraph, reading a soft break as the space it stands for. An authored
// deck pre-wraps Hangul by the eojeol with <a:br/> between runs, and the space at the wrap is gone: "올해 상반기에도"
// is stored as "올해", a break, "상반기에도", so the phrase the reader sees could never be found. A space in find
// matches a space or a break; a break inside a match is removed with it, so the new words run as one line. A match
// never crosses from one paragraph (or shape) into the next.
export function replaceInParagraphs(
  xml,
  find,
  replacement,
  { paragraph = 'a:p', run = 'a:t', lineBreak = 'a:br' } = {}
) {
  if (!find) throw new Error('replace_text requires non-empty find');
  const words = String(find).trim().split(/\s+/).filter(Boolean);
  if (!words.length) throw new Error('replace_text requires non-empty find');
  const lead = /^\s/.test(find) ? '[ \\n]+' : '',
    tail = /\s$/.test(find) ? '[ \\n]+' : '';
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
  const pattern = new RegExp(`${lead}${words.map(tagPattern).join('[ \\n]+')}${tail}`, 'g');
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
  const tokenPattern = new RegExp(
    `<${tagPattern(run)}(\\s[^>]*)?>([\\s\\S]*?)</${tagPattern(run)}>|<${tagPattern(lineBreak)}\\b(?:[^>]*?/>|[^>]*>[\\s\\S]*?</${tagPattern(lineBreak)}>)`,
    'g'
  );
  let count = 0;
  const next = String(xml).replace(
    // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
    new RegExp(`<${tagPattern(paragraph)}\\b[^>]*>[\\s\\S]*?</${tagPattern(paragraph)}>`, 'g'),
    (source) => {
      const tokens = paragraphTokens(source, tokenPattern);
      const matches = [
        ...tokens
          .map((token) => token.text)
          .join('')
          .matchAll(pattern),
      ];
      if (!matches.length) return source;
      count += matches.length;
      replaceTokenMatches(tokens, matches, replacement);
      return renderParagraphTokens(source, tokens, run);
    }
  );
  return { xml: next, count };
}
export function paragraphTexts(xml, tag) {
  return textNodes(xml, tag)
    .map((node) => node.text)
    .filter(Boolean);
}

// Text of a block as a reader sees it: runs joined as written (a bold run mid-sentence carries no
// space), a line break (<a:br>, <w:br>) as '\n', a run's tab (<w:tab/>, never a tab-stop definition,
// which carries attributes) as '\t', and paragraphs (<a:p>, <w:p>) separated by '\n'.
// paragraphTexts() keeps the raw run list for editing; this is the read side.
// The scan is a token walk, not a paragraph extraction, so a slice that starts or ends inside a
// paragraph (a comment range, a revision span) keeps every run and still marks the paragraph ends
// it crosses; an empty paragraph (<w:p/>, <a:p></a:p>) is one blank line; trailing blanks are dropped.
export function blockText(xml, tag) {
  const prefix = tagPattern(String(tag).split(':')[0]);
  const run = tagPattern(tag);
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
  const token = new RegExp(
    `<${run}(?:\\s[^>]*)?>([\\s\\S]*?)</${run}>` +
      `|<${prefix}:br\\b(?:[^>]*?/>|[^>]*>[\\s\\S]*?</${prefix}:br>)` +
      `|(<${prefix}:tab\\s*/>)` +
      `|</${prefix}:p>|<${prefix}:p\\b[^>]*/>`,
    'g'
  );
  let text = '';
  for (const match of String(xml || '').matchAll(token)) {
    if (match[2]) text += '\t';
    else if (match[1] === undefined) text += '\n';
    else text += xmlDecode(match[1]);
  }
  return text.replace(/\n+$/, '');
}

export function topLevelElements(fragment, acceptedTags) {
  const accepted = new Set(acceptedTags);
  const elements = [];
  const stack = [];
  let tracked = null;
  const regex = /<([/]?)([A-Za-z_][\w:.-]*)(?:\s[^<>]*?)?([/]?)>/g;
  for (let match = regex.exec(fragment); match; match = regex.exec(fragment)) {
    const closing = match[1] === '/';
    const name = match[2];
    const selfClosing = match[3] === '/';
    if (closing) {
      const opened = stack.pop();
      if (tracked && stack.length === 0 && opened === tracked.name) {
        elements.push({
          name: tracked.name,
          start: tracked.start,
          end: regex.lastIndex,
          xml: fragment.slice(tracked.start, regex.lastIndex),
        });
        tracked = null;
      }
      continue;
    }
    if (stack.length === 0 && accepted.has(name)) {
      if (selfClosing) {
        elements.push({ name, start: match.index, end: regex.lastIndex, xml: match[0] });
      } else {
        tracked = { name, start: match.index };
      }
    }
    if (!selfClosing) stack.push(name);
  }
  return elements;
}

export function containerInner(xml, tag, from = 0) {
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
  const opener = new RegExp(`<${tagPattern(tag)}(?:\\s[^>]*?)?(/?)>`, 'g');
  opener.lastIndex = from;
  let open = opener.exec(xml);
  while (open && open[1] === '/') open = opener.exec(xml);
  if (!open) return null;
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
  const scanner = new RegExp(`<${tagPattern(tag)}(?:\\s[^>]*?)?(/?)>|</${tagPattern(tag)}>`, 'g');
  scanner.lastIndex = open.index + open[0].length;
  let depth = 1;
  for (let match = scanner.exec(xml); match; match = scanner.exec(xml)) {
    if (match[0].startsWith('</')) {
      depth -= 1;
      if (depth > 0) continue;
      const start = open.index + open[0].length;
      return { start, end: match.index, inner: xml.slice(start, match.index) };
    }
    if (match[1] !== '/') depth += 1;
  }
  return null;
}

export function setXmlAttribute(attributes, name, value) {
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp name is a literal attribute name at every call
  const pattern = new RegExp(`\\b${name}="[^"]*"`, 'i');
  return pattern.test(attributes)
    ? attributes.replace(pattern, () => `${name}="${value}"`)
    : `${attributes} ${name}="${value}"`;
}

export function elementSpans(fragment, tag) {
  const spans = [];
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
  const regex = new RegExp(`<${tagPattern(tag)}\\b([^>]*?)(\\/>|>[\\s\\S]*?<\\/${tagPattern(tag)}>)`, 'g');
  for (let match = regex.exec(fragment); match; match = regex.exec(fragment)) {
    spans.push({
      start: match.index,
      end: regex.lastIndex,
      attrs: match[1],
      xml: match[0],
    });
  }
  return spans;
}

export function containerBody(xml, tag) {
  if (xml.endsWith('/>')) return '';
  return xml.slice(xml.indexOf('>') + 1, xml.lastIndexOf(`</${tag}>`));
}

export const XML_HEADER = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\r\n';

export function upsertOrderedChild(xml, order, tag, element) {
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
  const pattern = new RegExp(`<${tagPattern(tag)}\\b[^>]*?(?:\\/>|>[\\s\\S]*?<\\/${tagPattern(tag)}>)`);
  const stripped = xml.replace(pattern, '');
  if (!element) return stripped;
  for (const candidate of order.slice(order.indexOf(tag) + 1)) {
    // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp the interpolated text is regex-escaped
    const found = new RegExp(
      `<${tagPattern(candidate)}\\b[^>]*?(?:\\/>|>[\\s\\S]*?<\\/${tagPattern(candidate)}>)`
    ).exec(stripped);
    if (found) return `${stripped.slice(0, found.index)}${element}${stripped.slice(found.index)}`;
  }
  return stripped.replace(/<\/[A-Za-z:]+>\s*$/, (close) => `${element}${close}`);
}

export function xmlAttribute(attributes, name) {
  // nosemgrep: javascript.lang.security.audit.detect-non-literal-regexp.detect-non-literal-regexp name is a literal attribute name at every call
  return new RegExp(`\\b${name}="([^"]*)"`, 'i').exec(attributes)?.[1] || '';
}

// Whether word/settings.xml says new edits are recorded as revisions. Word
// drops the element when the author turns tracking off, but a converted or
// template-based file writes it as w:val="false" instead — reading the element
// alone would call that document tracked and leave its edits silently plain.
export function settingsTrackChanges(settingsXml = '') {
  const element = /<w:trackRevisions\b([^>]*)\/?>/.exec(settingsXml || '');
  if (!element) return false;
  const declared = xmlAttribute(element[1], 'w:val');
  return !['0', 'false', 'off'].includes(declared.toLowerCase());
}
