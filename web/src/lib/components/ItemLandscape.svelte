<script lang="ts">
	import { cardText } from '#lib/items.ts';
	import { t, type Schemas } from '@kinovna/core';
	import { LandscapeCard } from '@kinovna/ui';

	/** 16:9 card with a play button (continue watching, next up). */
	let {
		item,
		progress = null,
		badge = null
	}: { item: Schemas['ItemSummaryDto']; progress?: number | null; badge?: string | null } = $props();

	let text = $derived(cardText(item));
	let playable = $derived(item.kind === 'movie' || item.kind === 'episode');
</script>

<LandscapeCard
	href="/items/{item.id}"
	playHref={playable && item.available ? `/watch/${item.id}` : null}
	playLabel={t('player.play')}
	title={text.title}
	subtitle={text.subtitle}
	image={item.images.still ?? item.images.backdrop ?? item.images.poster}
	kind={item.kind}
	progress={progress ?? item.user_data?.progress ?? null}
	watched={item.user_data?.watched ?? false}
	{badge}
	locked={item.locked}
/>
