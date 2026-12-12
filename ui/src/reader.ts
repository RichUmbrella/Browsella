// SPDX-License-Identifier: GPL-3.0-or-later
import { Readability } from '@mozilla/readability';
import DOMPurify from 'dompurify';
import { createElement } from 'react';
import type { ReactNode } from 'react';

export interface Article {
  title: string;
  byline: string | null;
  content: ReactNode;
}

function renderNodes(parent: ParentNode): ReactNode {
  return [...parent.childNodes].map((node, index) => {
    if (node.nodeType === Node.TEXT_NODE) return node.textContent;
    if (node instanceof Element) {
      const children = node.hasChildNodes() ? renderNodes(node) : undefined;
      const href = node.localName === 'a' ? node.getAttribute('href') : null;
      const safeHref = href && /^https?:\/\//i.test(href) ? href : undefined;
      return createElement(node.localName, safeHref ? {key: index, href: safeHref} : {key: index}, children);
    }
    return null;
  });
}

export function extractArticle(source: string): Article | null {
  // Scrub before parsing so fixture markup cannot start subresource loads.
  // Browser integration must supply a detached snapshot from an isolated world.
  const cleaned = DOMPurify.sanitize(source, {
    ALLOWED_TAGS: ['article', 'main', 'section', 'div', 'p', 'h1', 'h2', 'h3',
      'blockquote', 'pre', 'code', 'ul', 'ol', 'li', 'strong', 'em', 'span', 'br', 'a'],
    ALLOWED_ATTR: ['class', 'lang', 'href'],
    ALLOW_DATA_ATTR: false,
    RETURN_DOM_FRAGMENT: true,
  });
  if (!cleaned) return null;
  const document = window.document.implementation.createHTMLDocument();
  document.body.append(cleaned);
  // The sanitized fixture preserves headings but discards head metadata.
  document.title = document.querySelector('h1')?.textContent?.trim() ?? '';
  const article = new Readability(document).parse();
  if (!article) return null;
  const content = DOMPurify.sanitize(article.content ?? '', {
    ALLOWED_TAGS: ['article', 'section', 'div', 'p', 'h1', 'h2', 'h3',
      'blockquote', 'pre', 'code', 'ul', 'ol', 'li', 'strong', 'em', 'span', 'br', 'a'],
    ALLOWED_ATTR: ['href'],
    RETURN_DOM_FRAGMENT: true,
  });
  if (!content) return null;
  return {title: article.title || 'Reader', byline: article.byline ?? null, content: renderNodes(content)};
}
