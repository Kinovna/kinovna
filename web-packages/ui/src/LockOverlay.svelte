<script lang="ts">
	import { Lock } from '@lucide/svelte';
	import { t } from '@kinovna/core';

	/** Lock over a card image of a title locked by the profile's parental lock. */
	let { size = 28 }: { size?: number } = $props();
</script>

<div class="absolute inset-0 flex flex-col items-center justify-center gap-2 bg-black/55 text-text">
	<span class="flex items-center justify-center rounded-full border border-line bg-surface/80 p-3 shadow-lg">
		<Lock {size} />
	</span>
	<span class="text-xs font-semibold tracking-wide uppercase">{t('parental.locked')}</span>
</div>
