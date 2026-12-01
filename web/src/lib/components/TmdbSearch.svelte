<script lang="ts">
	import LibraryMatches from '#lib/components/LibraryMatches.svelte';
	import { session } from '#lib/session.ts';
	import { candidateKey, metadataSources } from '#lib/metadata-sources.svelte.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Spinner, TextField } from '@kinovna/ui';
	import { ExternalLink, Film, Search, Tv } from '@lucide/svelte';

	type Candidate = Schemas['TmdbCandidate'];

	/** Searches TMDB; `kind` can be fixed (rematch) or chosen by the user. */
	let {
		kind = $bindable('movie'),
		fixedKind = false,
		initialQuery = '',
		initialYear = null,
		autoSearch = false,
		actionLabel,
		busyKey = null,
		pickExisting = false,
		library = true,
		currentId = null,
		onpick
	}: {
		kind?: 'movie' | 'tv';
		fixedKind?: boolean;
		initialQuery?: string;
		initialYear?: number | null;
		/** Search right away with the initial query (e.g. a name parsed from a file). */
		autoSearch?: boolean;
		actionLabel: string;
		/** Candidate for which an action is currently running (`candidateKey`). */
		busyKey?: string | null;
		/** Titles already in the library can be picked too (adding files to them), not only opened. */
		pickExisting?: boolean;
		/** Also search the Kinovna library (titles already in it, on top). */
		library?: boolean;
		/** Title being re-matched (marked as current in results, not "in library"). */
		currentId?: string | null;
		onpick: (candidate: Candidate) => void;
	} = $props();

	// svelte-ignore state_referenced_locally
	let query = $state(initialQuery);
	// svelte-ignore state_referenced_locally
	let year = $state(initialYear ? String(initialYear) : '');

	/** Searches once on mount when asked to (pre-filled from a file name). */
	function searchOnMount(_node: HTMLElement) {
		if (autoSearch && query.trim()) void search();
	}
	let results = $state.raw<Candidate[] | null>(null);
	/** Matches from the Kinovna library (without titles the source result already marked as in the library). */
	let libraryItems = $state.raw<Schemas['ItemSummaryDto'][]>([]);
	let libraryShown = $derived(
		libraryItems.filter((i) => !(results ?? []).some((r) => r.existing_item_id === i.id))
	);

	/** Library search; an error only hides the matches (the source search keeps running). */
	async function searchLibrary(q: string) {
		if (!library) return [];
		try {
			const page = await unwrap(
				session.client.GET('/api/v1/items', { params: { query: { q, kind: kind === 'tv' ? 'series' : 'movie', limit: 8 } } })
			);
			return page.items;
		} catch {
			return [];
		}
	}
	/** Search source (TMDB, IMDb from a plugin...). */
	let provider = $state('tmdb');

	function loadSources(_node: HTMLElement) {
		void metadataSources.load();
	}
	let loading = $state(false);
	let error = $state<string | null>(null);

	async function search(event?: SubmitEvent) {
		event?.preventDefault();
		if (!query.trim()) return;
		loading = true;
		error = null;
		const found = searchLibrary(query.trim());
		try {
			results = await unwrap(
				session.client.GET('/api/v1/admin/tmdb/search', {
					params: { query: { q: query.trim(), kind, year: year ? Number(year) : undefined, provider } }
				})
			);
		} catch (e) {
			error = errorMessage(e);
			results = null;
		} finally {
			libraryItems = await found;
			loading = false;
		}
	}

	/** Candidate source name (TMDB, ČSFD...) for the ID row. */
	function sourceName(c: Candidate) {
		return metadataSources.list.find((s) => s.id === (c.provider || 'tmdb'))?.name ?? c.provider ?? 'TMDB';
	}

	/** TMDB returns originals; a smaller size is enough for the list. */
	function thumb(url: string | null | undefined) {
		return url?.replace('/t/p/original/', '/t/p/w185/') ?? null;
	}
</script>

{#if metadataSources.list.length > 1}
	<div class="mb-3 flex items-center gap-2 text-sm">
		<span class="text-faint">{t('add.source')}</span>
		<div class="flex rounded-lg border border-line bg-surface-2 p-1">
			{#each metadataSources.list as source (source.id)}
				<button
					type="button"
					class={['rounded-md px-3 py-1 text-sm font-medium', provider === source.id ? 'bg-accent text-accent-ink' : 'text-muted hover:text-text']}
					onclick={() => {
						provider = source.id;
						if (query.trim()) void search();
					}}
				>
					{source.name}
				</button>
			{/each}
		</div>
	</div>
{/if}

<form class="flex flex-col gap-3 sm:flex-row sm:items-end" onsubmit={search} {@attach searchOnMount} {@attach loadSources}>
	{#if !fixedKind}
		<div class="flex rounded-lg border border-line bg-surface-2 p-1">
			{#each [{ id: 'movie', label: t('add.movie') }, { id: 'tv', label: t('add.series') }] as option (option.id)}
				<button
					type="button"
					class={[
						'rounded-md px-3 py-1.5 text-sm font-medium',
						kind === option.id ? 'bg-accent text-accent-ink' : 'text-muted hover:text-text'
					]}
					onclick={() => (kind = option.id as 'movie' | 'tv')}
				>
					{option.label}
				</button>
			{/each}
		</div>
	{/if}
	<div class="flex-1">
		<TextField aria-label={t('common.search')} placeholder={t('add.searchTmdb')} bind:value={query} />
	</div>
	<div class="w-full sm:w-28">
		<TextField aria-label={t('add.year')} placeholder={t('add.year')} type="number" bind:value={year} />
	</div>
	<Button type="submit" variant="primary" {loading}>
		{#snippet icon()}<Search size={16} />{/snippet}
		{t('common.search')}
	</Button>
</form>

<div class="mt-5">
	{#if !loading}
		<LibraryMatches items={libraryShown} {actionLabel} {busyKey} {pickExisting} {onpick} />
	{/if}
	{#if loading}
		<div class="flex justify-center py-10 text-accent"><Spinner /></div>
	{:else if error}
		<p class="text-sm text-danger">{error}</p>
	{:else if results && results.length === 0}
		<p class="py-6 text-center text-sm text-muted">{t('add.noResults')}</p>
	{:else if results}
		<ul class="flex flex-col divide-y divide-line">
			{#each results as result (candidateKey(result))}
				<li class="flex items-center gap-4 py-3">
					<div class="h-24 w-16 shrink-0 overflow-hidden rounded-lg border border-line bg-surface-2">
						{#if result.poster_url}
							<img src={thumb(result.poster_url)} alt="" loading="lazy" class="size-full object-cover" />
						{:else}
							<div class="flex size-full items-center justify-center text-faint">
								{#if result.kind === 'series'}<Tv size={20} />{:else}<Film size={20} />{/if}
							</div>
						{/if}
					</div>
					<div class="min-w-0 flex-1">
						<p class="font-medium text-text">
							{result.title}
							{#if result.year}<span class="text-muted">({result.year})</span>{/if}
						</p>
						{#if result.original_title && result.original_title !== result.title}
							<p class="text-sm text-muted">{result.original_title}</p>
						{/if}
						<p class="mt-0.5 flex items-center gap-1 font-mono text-xs text-faint">
							{sourceName(result)} {result.external_id || result.tmdb_id}
							{#if result.url}
								<a
									href={result.url}
									target="_blank"
									rel="noopener noreferrer"
									class="rounded p-0.5 text-muted hover:text-accent"
									aria-label={t('add.openAtSource', { source: sourceName(result) })}
									title={t('add.openAtSource', { source: sourceName(result) })}
								>
									<ExternalLink size={12} />
								</a>
							{/if}
						</p>
						{#if result.overview}<p class="mt-1 line-clamp-2 text-sm text-faint">{result.overview}</p>{/if}
					</div>
					{#snippet pickButton()}
						<Button size="sm" variant="primary" loading={busyKey === candidateKey(result)} onclick={() => onpick(result)}>
							{actionLabel}
						</Button>
					{/snippet}
					{#if currentId && result.existing_item_id === currentId}
						<Badge tone="success">{t('add.currentMatch')}</Badge>
					{:else if result.existing_item_id}
						<div class="flex flex-col items-end gap-2">
							<Badge tone="success">{t('add.inLibrary')}</Badge>
							<div class="flex gap-2">
								<Button size="sm" variant={pickExisting ? 'ghost' : 'secondary'} href="/items/{result.existing_item_id}">{t('add.open')}</Button>
								{#if pickExisting}{@render pickButton()}{/if}
							</div>
						</div>
					{:else}
						{@render pickButton()}
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
</div>
