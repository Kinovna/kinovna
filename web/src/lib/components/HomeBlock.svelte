<script lang="ts">
	import type { HomeBlock } from '#lib/home.ts';
	import { POSTER_GRID, cardText } from '#lib/items.ts';
	import { t, type Schemas } from '@kinovna/core';
	import { Badge, Carousel } from '@kinovna/ui';
	import { ChevronRight, Info } from '@lucide/svelte';
	import CountdownBlock from './CountdownBlock.svelte';
	import ItemLandscape from './ItemLandscape.svelte';
	import ItemPoster from './ItemPoster.svelte';
	import TitleButtons from './TitleButtons.svelte';

	/** One home screen block; only items the server resolved (and the user may see) are shown. */
	let { block, items }: { block: HomeBlock; items: Record<string, Schemas['ItemSummaryDto']> } = $props();

	/** The title a banner, feature or countdown points to. */
	let item = $derived(
		block.type === 'banner' || block.type === 'feature' || block.type === 'countdown'
			? block.item_id
				? items[block.item_id]
				: undefined
			: undefined
	);
</script>

{#if block.type === 'row'}
	<section class="mb-10">
		{#if block.link}
			<a href={block.link} class="group mb-3 flex w-fit items-center gap-2 text-text hover:text-accent">
				<h2 class="text-lg font-semibold">{block.title}</h2>
				<span class="flex items-center text-sm text-muted group-hover:text-accent">{t('common.showAll')}<ChevronRight size={16} /></span>
			</a>
		{:else}
			<h2 class="mb-3 text-lg font-semibold text-text">{block.title}</h2>
		{/if}
		<Carousel label={block.title} previousLabel={t('common.previous')} nextLabel={t('common.next')} class="-mx-4 scroll-px-4 px-4 md:-mx-8 md:scroll-px-8 md:px-8">
			{#each block.items as entry (entry.item_id)}
				{@const entryItem = items[entry.item_id]}
				{#if entryItem}
					{#if block.style === 'landscape'}
						<ItemLandscape item={entryItem} progress={entry.progress ?? null} badge={entry.badge ?? null} />
					{:else}
						<div class="w-40 shrink-0 md:w-44"><ItemPoster item={entryItem} badge={entry.badge ?? null} /></div>
					{/if}
				{/if}
			{/each}
		</Carousel>
	</section>
{:else if block.type === 'grid'}
	<section class="mb-10">
		<h2 class="mb-3 text-lg font-semibold text-text">{block.title}</h2>
		<div class={POSTER_GRID}>
			{#each block.items as entry (entry.item_id)}
				{@const entryItem = items[entry.item_id]}
				{#if entryItem}<ItemPoster item={entryItem} badge={entry.badge ?? null} />{/if}
			{/each}
		</div>
	</section>
{:else if block.type === 'banner' && item}
	<section class="relative mb-10 overflow-hidden rounded-2xl border border-line">
		{#if item.images.backdrop}
			<img src="{item.images.backdrop}&w=1920" alt="" class="absolute inset-0 size-full object-cover opacity-50" />
		{/if}
		<div class="absolute inset-0 bg-gradient-to-r from-bg via-bg/80 to-transparent"></div>
		<div class="relative max-w-xl p-8">
			<h2 class="text-2xl font-bold text-text">{block.title ?? item.title}</h2>
			{#if block.text}<p class="mt-2 text-sm text-text/90">{block.text}</p>{/if}
			<div class="mt-4"><TitleButtons {item} /></div>
		</div>
	</section>
{:else if block.type === 'feature' && item}
	<section class="relative mb-10 overflow-hidden rounded-2xl border border-line bg-surface">
		{#if item.images.backdrop}
			<img src="{item.images.backdrop}&w=1920" alt="" class="absolute inset-0 size-full object-cover opacity-25 blur-sm" />
		{/if}
		<div class="absolute inset-0 bg-gradient-to-t from-bg via-bg/70 to-transparent"></div>
		<div class="relative flex flex-col gap-6 p-6 sm:flex-row md:p-8">
			{#if item.images.poster}
				<img src="{item.images.poster}&w=480" alt="" class="w-36 shrink-0 self-start rounded-xl shadow-2xl md:w-48" />
			{/if}
			<div class="flex min-w-0 flex-col gap-3">
				{#if block.tags?.length}
					<div class="flex flex-wrap gap-1.5">
						{#each block.tags as tag (tag)}<Badge tone="accent">{tag}</Badge>{/each}
					</div>
				{/if}
				<h2 class="text-2xl font-bold text-text md:text-3xl">{block.title ?? item.title}</h2>
				<p class="text-sm text-muted">{cardText(item).subtitle}</p>
				{#if block.text}<p class="max-w-2xl text-sm leading-relaxed text-text/90">{block.text}</p>{/if}
				<div class="mt-1"><TitleButtons {item} /></div>
			</div>
		</div>
	</section>
{:else if block.type === 'countdown' && (!block.item_id || item)}
	<CountdownBlock
		title={block.title}
		at={block.at}
		text={block.text ?? null}
		endedText={block.ended_text ?? null}
		item={item ?? null}
		image={block.image_url ?? null}
	/>
{:else if block.type === 'notice'}
	<section class="mb-8 flex gap-3 rounded-2xl border border-line bg-surface p-4">
		<Info size={20} class="mt-0.5 shrink-0 text-accent" />
		<div>
			{#if block.title}<p class="font-semibold text-text">{block.title}</p>{/if}
			<p class="text-sm text-muted">{block.text}</p>
		</div>
	</section>
{/if}
