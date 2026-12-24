<script lang="ts">
  /// The settings an app's manifest declares (`settings`), as the agent keeps
  /// them: it checks what is entered, and says of a secret only that it is set.

  import { Button, Dialog, IconButton, Input, Row, Select, Spinner, Switch } from '../../lk'
  import { LL, locale } from '../../../i18n/i18n-svelte'
  import { pick } from '../../../components/stack/text'
  import { api, ApiError } from '../../../lib/api'
  import { errorText } from '../../../lib/errorText'
  import type { AppSetting, AppSettingProblem, LocalizedText } from '../../../types'

  interface Props {
    appId: string
    title: string
    onclose: () => void
  }

  const { appId, title, onclose }: Props = $props()

  let settings = $state<AppSetting[]>([])
  /// As typed; a number too, for the agent to refuse what is none.
  let typed = $state<Record<string, string>>({})
  let flags = $state<Record<string, boolean>>({})
  /// Secrets set and left as they are.
  let kept = $state<Record<string, boolean>>({})
  let problems = $state<Record<string, AppSettingProblem>>({})
  let error = $state('')
  let busy = $state(false)

  const words = (text: string | LocalizedText | undefined) => (typeof text === 'string' ? text : pick(text, $locale))

  $effect(() => {
    void load(appId)
  })

  async function load(id: string) {
    try {
      const { settings: form } = await api.appSettings(id)
      if (id !== appId) return
      typed = Object.fromEntries(form.map((s) => [s.key, s.type === 'bool' ? '' : String(s.value ?? '')]))
      flags = Object.fromEntries(form.filter((s) => s.type === 'bool').map((s) => [s.key, s.value === true]))
      kept = Object.fromEntries(form.filter((s) => s.type === 'secret').map((s) => [s.key, s.set]))
      settings = form
    } catch (e) {
      if (id === appId) error = errorText(e)
    }
  }

  function entered(s: AppSetting): unknown {
    const text = typed[s.key]
    if (s.type === 'bool') return flags[s.key]
    if (s.type === 'secret') return !text && kept[s.key] ? null : text
    if (s.type === 'number') {
      const n = text.trim()
      return n === '' ? null : Number.isFinite(Number(n)) ? Number(n) : n
    }
    return text === '' ? null : text
  }

  async function save(event: SubmitEvent) {
    event.preventDefault()
    if (busy) return
    busy = true
    error = ''
    problems = {}
    try {
      await api.saveAppSettings(appId, Object.fromEntries(settings.map((s) => [s.key, entered(s)])))
      onclose()
    } catch (e) {
      const body = e instanceof ApiError ? (e.body as { problems?: typeof problems } | undefined) : undefined
      if (body?.problems) problems = body.problems
      else error = errorText(e)
    } finally {
      busy = false
    }
  }

  function problemOf(s: AppSetting): string | undefined {
    const problem = problems[s.key]
    if (!problem) return undefined
    switch (problem) {
      case 'required':
        return $LL.settingsAppSettingRequired()
      case 'wrongType':
        return $LL.settingsAppSettingNumber()
      case 'notWhole':
        return $LL.settingsAppSettingWhole()
      case 'tooLong':
        return $LL.settingsAppSettingTooLong({ max: 'maxLength' in s && s.maxLength ? s.maxLength : 4096 })
      case 'outOfRange': {
        if (s.type !== 'number') break
        if (s.min !== undefined && s.max !== undefined) return $LL.settingsAppSettingRange({ min: s.min, max: s.max })
        if (s.min !== undefined) return $LL.settingsAppSettingMin({ min: s.min })
        if (s.max !== undefined) return $LL.settingsAppSettingMax({ max: s.max })
        break
      }
    }
    return $LL.settingsAppSettingInvalid()
  }

  const edited = (key: string) => delete problems[key]
</script>

<Dialog wide {title} {onclose}>
  <form id="app-settings" class="space-y-[13px]" onsubmit={save}>
    {#each settings as s (s.key)}
      {@const label = words(s.title)}
      {@const hint = words(s.description) || undefined}
      {#if s.type === 'bool'}
        <Row {label} sub={hint}>
          <Switch {label} bind:checked={flags[s.key]} />
        </Row>
      {:else if s.type === 'select'}
        <div>
          <Select
            {label}
            bind:value={typed[s.key]}
            onchange={() => edited(s.key)}
            options={[
              ...(typed[s.key] === '' ? [{ value: '', label: '—' }] : []),
              ...s.options.map((o) => ({ value: o.value, label: words(o.title) })),
            ]}
          />
          {#if problemOf(s) || hint}
            <span class="lk-field__hint" class:lk-field__hint--error={!!problemOf(s)}>{problemOf(s) ?? hint}</span>
          {/if}
        </div>
      {:else if s.type === 'secret'}
        <Input
          {label}
          {hint}
          type="password"
          autocomplete="off"
          placeholder={kept[s.key] ? $LL.settingsAppSettingSet() : undefined}
          maxlength={s.maxLength}
          error={problemOf(s)}
          bind:value={typed[s.key]}
          oninput={() => edited(s.key)}
        >
          {#snippet trailing()}
            {#if kept[s.key]}
              <IconButton
                icon="delete"
                label={$LL.settingsAppRemove()}
                size="sm"
                onclick={() => {
                  kept[s.key] = false
                  typed[s.key] = ''
                }}
              />
            {/if}
          {/snippet}
        </Input>
      {:else}
        <Input
          {label}
          {hint}
          inputmode={s.type === 'number' ? 'decimal' : undefined}
          maxlength={s.type === 'string' ? s.maxLength : undefined}
          error={problemOf(s)}
          bind:value={typed[s.key]}
          oninput={() => edited(s.key)}
        />
      {/if}
    {/each}
    {#if error}<p class="text-[13px] text-(--color-danger)" role="alert">{error}</p>{/if}
  </form>
  {#snippet actions()}
    <Button variant="secondary" type="button" onclick={onclose}>{$LL.cancel()}</Button>
    <Button type="submit" form="app-settings" disabled={busy || settings.length === 0}>
      {#if busy}<Spinner size={16} />{/if}
      {$LL.save()}
    </Button>
  {/snippet}
</Dialog>
