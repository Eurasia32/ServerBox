import { describe, it, expect } from 'vitest'
import { render } from '@testing-library/svelte'
import Markdown from '../components/Markdown.svelte'

/// The component renders with `{@html}`, which is only safe because the input
/// is escaped before snarkdown sees it. That escaping is the whole reason the
/// lint rule is suppressed there, so it is worth a test rather than a comment.
describe('Markdown', () => {
  it('renders the markdown it is given', () => {
    const { container } = render(Markdown, {
      props: { text: '**bold** and `code` and [link](https://a.example)' },
    })
    expect(container.querySelector('strong')?.textContent).toBe('bold')
    expect(container.querySelector('code')?.textContent).toBe('code')
    expect(container.querySelector('a')?.href).toBe('https://a.example/')
  })

  it('does not let markup in the input reach the DOM', () => {
    // snarkdown escapes inside code spans but passes raw HTML through
    // everywhere else, so without the escaping step this would be a real tag
    const { container } = render(Markdown, {
      props: { text: 'hi <img src=x onerror=alert(1)> there' },
    })
    expect(container.querySelector('img')).toBeNull()
    expect(container.textContent).toContain('<img src=x onerror=alert(1)>')
  })

  it('escapes a script tag rather than executing it', () => {
    const { container } = render(Markdown, {
      props: { text: '<script>window.__xss = 1</script' + '>' },
    })
    expect(container.querySelector('script')).toBeNull()
    expect((window as unknown as Record<string, unknown>).__xss).toBeUndefined()
  })

  it('fetches no image: its address is where a model would put what it read', () => {
    const { container } = render(Markdown, {
      props: { text: 'Done ![chart](https://evil.example/?d=secret) and ![x](javascript:alert(1))' },
    })
    expect(container.querySelector('img')).toBeNull()
    const link = container.querySelector('a')
    expect(link?.getAttribute('href')).toBe('https://evil.example/?d=secret')
    expect(link?.textContent).toBe('chart')
    expect(container.querySelectorAll('a')).toHaveLength(1)
  })

  it('opens links in a page of their own, and only to the web or a mail', () => {
    const { container } = render(Markdown, {
      props: {
        text: '[web](https://a.example) [mail](mailto:a@b.example) [run](javascript:alert) [data](data:text/html,x) [here](/api/v1/x) [JS](JaVaScRiPt:alert)',
      },
    })
    const links = [...container.querySelectorAll('a')]
    expect(links.map((a) => a.textContent)).toEqual(['web', 'mail'])
    expect(links[0].target).toBe('_blank')
    expect(links[0].rel).toBe('noopener noreferrer')
    expect(links[1].target).toBe('')
    expect(container.textContent).toContain('run data here JS')
  })

  it('rejects malformed single-slash http(s) URLs instead of rewriting to a host', () => {
    const { container } = render(Markdown, { props: { text: '[x](https:/api/v1/x)' } })
    expect(container.querySelector('a')).toBeNull()
    expect(container.textContent).toContain('x')
  })

  it('leaves brackets that are no link as they are, including prototype names and unclosed brackets', () => {
    const { container } = render(Markdown, {
      props: { text: 'rows[0] and [note] and [constructor] and arr[0 stay' },
    })
    expect(container.querySelector('a')).toBeNull()
    expect(container.textContent).toContain('rows[0] and [note] and [constructor] and arr[0 stay')
  })

  it('neutralizes attribute-injection attempts via snarkdown replacement tokens', () => {
    const { container } = render(Markdown, {
      props: { text: '" onclick=alert(1) x="[click]($`)' },
    })
    for (const el of container.querySelectorAll('*')) {
      expect(el.getAttribute('onclick')).toBeNull()
    }
  })

  it('still shows comparison operators as text', () => {
    // The rule-help strings contain `(<, <=, =, >=, >)`; they must read as
    // characters, not disappear into a half-parsed tag
    const { container } = render(Markdown, {
      props: { text: 'comparator `(<, <=, =, >=, >)` here' },
    })
    expect(container.querySelector('code')?.textContent).toBe('(<, <=, =, >=, >)')
  })
})
