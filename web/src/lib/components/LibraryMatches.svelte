<script lang="ts">
	import { candidateKey, type Candidate } from '#lib/metadata-sources.svelte.ts';
	import { t, type Schemas } from '@kinovna/core';
	import { Badge, Button } from '@kinovna/ui';
	import { Film, Library, Tv } from '@lucide/svelte';

	/** Titles from the Kinovna library that match the search (to avoid duplicates). */
	let {
		items,
		actionLabel,
		busyKey = null,
		pickExisting = false,
		onpick
	}: {
		items: Schemas['ItemSummaryDto'][];
		actionLabel: string;
		busyKey?: string | null;
		/** A library title can be selected (add files to it), otherwise it only opens. */
		pickExisting?: boolean;
		onpick: (candidate: Candidate) => void;
	} = $props();

	/** Library title as a search candidate (an existing item is selected). */
	function asCandidate(item: Schemas['ItemSummaryDto']): Candidate {
		return {
			tmdb_id: 0,
			provider: 'kinovna',
			external_id: item.id,
			kind: item.kind,
			title: item.title,
			original_title: item.original_title ?? null,
			year: item.year ?? null,
			overview: item.overview ?? null,
			poster_url: item.images.poster ?? null,
			existing_item_id: item.id,
			url: null
		};
	}
</script>

{#if items.length > 0}
	<section class="mb-5">
		<h3 class="mb-1 flex items-center gap-2 text-xs font-semibold tracking-wider text-faint uppercase">
			<Library size={14} />{t('add.libraryMatches')}
		</h3>
		<ul class="flex flex-col divide-y divide-line rounded-xl border border-accent/40 bg-accent/5 px-3">
			{#each items as item (item.id)}
				{@const candidate = asCandidate(item)}
				<li class="flex items-center gap-4 py-3">
					<div class="h-20 w-14 shrink-0 overflow-hidden rounded-lg border border-line bg-surface-2">
						{#if item.images.poster}
							<img src="{item.images.poster}&w=185" alt="" loading="lazy" class="size-full object-cover" />
						{:else}
							<div class="flex size-full items-center justify-center text-faint">
								{#if item.kind === 'series'}<Tv size={18} />{:else}<Film size={18} />{/if}
							</div>
						{/if}
					</div>
					<div class="min-w-0 flex-1">
						<p class="font-medium text-text">
							{item.title}
							{#if item.year}<span class="text-muted">({item.year})</span>{/if}
						</p>
						{#if item.original_title && item.original_title !== item.title}
							<p class="text-sm text-muted">{item.original_title}</p>
						{/if}
						<p class="text-xs text-faint">{t('add.libraryVersions', { count: item.versions })}</p>
					</div>
					<div class="flex flex-col items-end gap-2">
						<Badge tone="success">{t('add.inLibrary')}</Badge>
						<div class="flex gap-2">
							<Button size="sm" variant={pickExisting ? 'ghost' : 'secondary'} href="/items/{item.id}">{t('add.open')}</Button>
							{#if pickExisting}
								<Button size="sm" variant="primary" loading={busyKey === candidateKey(candidate)} onclick={() => onpick(candidate)}>
									{actionLabel}
								</Button>
							{/if}
						</div>
					</div>
				</li>
			{/each}
		</ul>
	</section>
{/if}
