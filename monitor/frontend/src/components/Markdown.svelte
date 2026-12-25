<script lang="ts">
  import snarkdown from 'snarkdown'

  interface Props {
    text: string
    class?: string
  }

  const { text, class: className = '' }: Props = $props()

  /// Snarkdown passes raw HTML outside code spans. Escape the input first so
  /// only markup generated from Markdown syntax reaches the DOM.
  const escapeHtml = (raw: string) =>
    raw.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')

  const LINKS = new Set(['http:', 'https:', 'mailto:'])
  const ALLOWED_TAGS = new Set([
    'A',
    'B',
    'BLOCKQUOTE',
    'BR',
    'CODE',
    'DEL',
    'EM',
    'H1',
    'H2',
    'H3',
    'H4',
    'H5',
    'H6',
    'HR',
    'I',
    'LI',
    'OL',
    'P',
    'PRE',
    'S',
    'STRONG',
    'UL',
  ])

  /// [url] in full, as read here: written as `https:/path` it would be a path
  /// of this page's own origin (or misparsed as a host by `new URL`).
  function safeUrl(url: string | null): string | null {
    const trimmed = url?.trim() ?? ''
    if (!trimmed) return null
    try {
      const { protocol, href } = new URL(trimmed)
      if (!LINKS.has(protocol)) return null
      if ((protocol === 'http:' || protocol === 'https:') && !/^https?:\/\/[^/]/i.test(trimmed)) {
        return null
      }
      return href
    } catch {
      return null
    }
  }

  /// The text may be a model's, which may be repeating what a log or a file
  /// told it to say. An image is fetched without a click, so its address can
  /// carry what the model read: it becomes a link. A link goes to a page of
  /// its own, never to a script in this one, which holds the session.
  function harmless(markup: string): string {
    // Inert: nothing in a template is fetched or run.
    const template = document.createElement('template')
    template.innerHTML = markup
    const link = (href: string) => {
      const a = document.createElement('a')
      a.href = href
      if (!href.startsWith('mailto:')) {
        a.target = '_blank'
        a.rel = 'noopener noreferrer'
      }
      return a
    }
    for (const img of template.content.querySelectorAll('img')) {
      const src = img.getAttribute('src')
      const href = safeUrl(src)
      const shown = document.createTextNode(img.alt || src || '')
      // Within a link it is only that link's text.
      if (href === null || img.closest('a')) {
        img.replaceWith(shown)
      } else {
        const a = link(href)
        a.append(shown)
        img.replaceWith(a)
      }
    }
    for (const old of template.content.querySelectorAll('a')) {
      const written = old.getAttribute('href')
      const href = safeUrl(written)
      if (href !== null) {
        const a = link(href)
        a.append(...old.childNodes)
        old.replaceWith(a)
      } else if (written === 'undefined') {
        // Brackets that were no link: `rows[0]`.
        old.replaceWith('[', ...old.childNodes, ']')
      } else if (written === null) {
        // Unclosed `[` such as `arr[0`.
        old.replaceWith('[', ...old.childNodes)
      } else {
        old.replaceWith(...old.childNodes)
      }
    }
    // Enforce an explicit tag/attribute allowlist so safety does not rely on
    // snarkdown's internal regexes alone.
    for (const el of Array.from(template.content.querySelectorAll('*'))) {
      if (!ALLOWED_TAGS.has(el.tagName)) {
        el.replaceWith(...el.childNodes)
        continue
      }
      for (const attr of Array.from(el.attributes)) {
        const keep =
          (el.tagName === 'A' && (attr.name === 'href' || attr.name === 'target' || attr.name === 'rel')) ||
          ((el.tagName === 'CODE' || el.tagName === 'PRE') && attr.name === 'class')
        if (!keep) el.removeAttribute(attr.name)
      }
    }
    return template.innerHTML
  }

  // Pass a null-prototype link table so `[constructor]` / `[toString]` cannot
  // resolve against Object.prototype.
  const html = $derived(harmless(snarkdown(escapeHtml(text), Object.create(null) as Record<string, string>)))
</script>

<div class="markdown-body {className}">
  <!-- Renders only the tags snarkdown itself produced: the input was escaped
       above, so nothing in it can introduce markup of its own, and what those
       tags may point at is decided there too. -->
  <!-- eslint-disable-next-line svelte/no-at-html-tags -->
  {@html html}
</div>

<style>
  .markdown-body :global(p) {
    margin: 0;
  }
  .markdown-body :global(p + p) {
    margin-top: 0.5em;
  }
  .markdown-body :global(code) {
    background: var(--surface-control);
    padding: 0.1em 0.4em;
    border-radius: var(--radius-xs);
    font-family: var(--font-mono);
    font-size: 0.9em;
  }
  .markdown-body :global(strong) {
    font-weight: var(--weight-semibold);
    color: var(--text-primary);
  }
  .markdown-body :global(ul) {
    margin: 0.35em 0 0;
    padding-left: 1.1em;
    list-style: disc;
  }
  .markdown-body :global(li) {
    margin: 0.25em 0;
  }
  .markdown-body :global(li + li) {
    margin-top: 0.25em;
  }
  .markdown-body :global(a) {
    color: var(--color-accent-text);
  }
</style>
