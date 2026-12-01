<script lang="ts">
	import { t, type Schemas } from '@kinovna/core';
	import { Button } from '@kinovna/ui';
	import { Info, Play } from '@lucide/svelte';

	/** Play (movies and episodes) and detail buttons of a highlighted title. */
	let { item }: { item: Schemas['ItemSummaryDto'] } = $props();
</script>

<div class="flex flex-wrap gap-2">
	{#if item.kind === 'movie' || item.kind === 'episode'}
		<Button variant="primary" href="/watch/{item.id}">
			{#snippet icon()}<Play size={16} class="fill-current" />{/snippet}
			{t('player.play')}
		</Button>
	{/if}
	<Button href="/items/{item.id}">
		{#snippet icon()}<Info size={16} />{/snippet}
		{t('home.detail')}
	</Button>
</div>
