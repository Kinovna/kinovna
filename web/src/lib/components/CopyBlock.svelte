<script lang="ts">
	import { copyText } from '#lib/clipboard.ts';
	import { t } from '@kinovna/core';
	import { toast } from '@kinovna/ui';
	import { Copy } from '@lucide/svelte';

	/** Command or link in a box with a Copy button. */
	let { text, class: className = '' }: { text: string; class?: string } = $props();

	async function copy() {
		try {
			await copyText(text);
			toast.success(t('common.copied'));
		} catch {
			toast.error(t('errors.unknown'));
		}
	}
</script>

<div class={['flex items-start gap-2 rounded-lg border border-line bg-bg/60 py-2 pr-2 pl-3', className]}>
	<pre class="min-w-0 flex-1 overflow-x-auto py-1 font-mono text-xs text-text">{text}</pre>
	<button class="shrink-0 rounded p-1.5 text-faint hover:bg-surface-3 hover:text-text" title={t('common.copy')} aria-label={t('common.copy')} onclick={copy}>
		<Copy size={14} />
	</button>
</div>
