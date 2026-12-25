<script lang="ts">
  /// In the place of a page's settings when they could not be read: with a form
  /// shown instead, a save would replace what is stored with what was never read.

  import { Button } from '../../lk'
  import { LL } from '../../../i18n/i18n-svelte'

  interface Props {
    error: string | null
    onretry: () => void
  }

  const { error, onretry }: Props = $props()
</script>

<div class="flex flex-col items-start gap-[11px] px-[2px]">
  {#if error}<p class="text-[13px] break-all text-(--color-danger)">{error}</p>{/if}
  <Button variant="secondary" size="sm" icon="refresh" onclick={onretry}>{$LL.refresh()}</Button>
</div>
