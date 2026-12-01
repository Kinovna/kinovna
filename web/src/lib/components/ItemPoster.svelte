<script lang="ts">
	import { cardText } from '#lib/items.ts';
	import type { Schemas } from '@kinovna/core';
	import { PosterCard } from '@kinovna/ui';

	/** Poster card for a library item including the user's watch state. */
	let { item, badge = null }: { item: Schemas['ItemSummaryDto']; badge?: string | null } = $props();

	let text = $derived(cardText(item));
</script>

<PosterCard
	href="/items/{item.id}"
	title={text.title}
	subtitle={text.subtitle}
	poster={item.images.poster}
	kind={item.kind}
	badges={item.badges}
	dimmed={item.kind === 'movie' && !item.available}
	progress={item.user_data?.progress ?? null}
	watched={item.user_data?.watched ?? false}
	unwatched={item.user_data?.unwatched_count ?? null}
	{badge}
	locked={item.locked}
/>
