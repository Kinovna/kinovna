<script lang="ts">
	import { POSTER_GRID } from '#lib/items.ts';
	import { languageOptions } from '#lib/languages.ts';
	import { FILTER_PARAMS, defaultDescending, listQuery, rememberSort } from '#lib/library.ts';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, errorMessage, t, unwrap } from '@kinovna/core';
	import { Button, EmptyState, PageHeader, SelectField, Tabs, toast } from '@kinovna/ui';
	import ItemPoster from '#lib/components/ItemPoster.svelte';
	import { ArrowDownWideNarrow, ArrowUpNarrowWide, Clapperboard, Plus, Search } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	// list from `load`; "load more" appends to it (deriveds are writable)
	let items = $derived(data.page.items);
	let cursor = $derived(data.page.next_cursor ?? null);
	let loadingMore = $state(false);

	let params = $derived(page.url.searchParams);
	let kind = $derived(params.get('kind') ?? 'all');
	// svelte-ignore state_referenced_locally
	let search = $state(params.get('q') ?? '');

	function setParam(name: string, value: string | null) {
		const url = new URL(page.url.href);
		if (value && value !== 'all') url.searchParams.set(name, value);
		else url.searchParams.delete(name);
		goto(url, { replace: true, reset: false });
	}

	async function loadMore() {
		if (!cursor) return;
		loadingMore = true;
		try {
			const next = await unwrap(session.client.GET('/api/v1/items', { params: { query: listQuery(page.url, cursor) } }));
			items = [...items, ...next.items];
			cursor = next.next_cursor ?? null;
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			loadingMore = false;
		}
	}

	let searchTimer: ReturnType<typeof setTimeout> | undefined;
	function onSearch() {
		clearTimeout(searchTimer);
		searchTimer = setTimeout(() => setParam('q', search.trim() || null), 300);
	}

	let filtered = $derived(FILTER_PARAMS.some((f) => f !== 'kind' && params.has(f)));

	/** Current direction: explicit `?order=`, otherwise the default of the sort. */
	let descending = $derived(params.has('order') ? params.get('order') === 'desc' : defaultDescending(params.get('sort')));

	/** A new sort starts in its default direction. */
	function setSort(value: string) {
		const url = new URL(page.url.href);
		if (value) url.searchParams.set('sort', value);
		else url.searchParams.delete('sort');
		url.searchParams.delete('order');
		rememberSort(url);
		goto(url, { replace: true, reset: false });
	}

	function setOrder(value: 'asc' | 'desc') {
		const url = new URL(page.url.href);
		url.searchParams.set('order', value);
		rememberSort(url);
		goto(url, { replace: true, reset: false });
	}

	/** Genres with title counts; the chosen genre stays selectable even when the tab has none. */
	let genreOptions = $derived.by(() => {
		const current = params.get('genre');
		const genres = data.genres.map((g) => ({ value: g.name, label: `${g.name} (${g.count})` }));
		if (current && !data.genres.some((g) => g.name === current)) genres.unshift({ value: current, label: current });
		return [{ value: '', label: `${t('library.genre')}: ${t('library.any')}` }, ...genres];
	});

	let tabs = $derived([
		{ id: 'all', label: t('library.kind.all') },
		{ id: 'movie', label: t('library.kind.movie') },
		{ id: 'series', label: t('library.kind.series') }
	]);
</script>

<svelte:head><title>{t('library.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('library.title')}>
	{#snippet actions()}
		{#if session.can(PERMISSIONS.libraryAdd)}
			<Button variant="primary" href="/admin/add">
				{#snippet icon()}<Plus size={18} />{/snippet}
				{t('nav.add')}
			</Button>
		{/if}
	{/snippet}
</PageHeader>

<Tabs {tabs} bind:active={() => kind, (v) => setParam('kind', v)} />

<div class="mb-8 grid gap-3 sm:grid-cols-2 lg:grid-cols-4 xl:grid-cols-7">
	<label class="relative sm:col-span-2">
		<span class="sr-only">{t('common.search')}</span>
		<Search size={16} class="pointer-events-none absolute top-3 left-3 text-faint" />
		<input
			type="search"
			bind:value={search}
			oninput={onSearch}
			placeholder={t('library.searchPlaceholder')}
			class="h-10 w-full rounded-lg border border-line bg-surface-2 pr-3 pl-9 text-sm text-text placeholder:text-faint focus:border-accent focus:outline-none"
		/>
	</label>
	<div class="flex gap-2">
		<div class="min-w-0 flex-1">
			<SelectField
				aria-label={t('library.sort.label')}
				options={[
					{ value: '', label: t('library.sort.title') },
					{ value: 'year', label: t('library.sort.year') },
					{ value: 'added', label: t('library.sort.added') },
					{ value: 'rating', label: t('library.sort.rating') }
				]}
				bind:value={() => params.get('sort') ?? '', setSort}
			/>
		</div>
		<button
			class="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg border border-line bg-surface-2 text-muted transition-colors hover:text-text"
			onclick={() => setOrder(descending ? 'asc' : 'desc')}
			aria-label={descending ? t('library.sort.descending') : t('library.sort.ascending')}
			title={descending ? t('library.sort.descending') : t('library.sort.ascending')}
		>
			{#if descending}<ArrowDownWideNarrow size={18} />{:else}<ArrowUpNarrowWide size={18} />{/if}
		</button>
	</div>
	<SelectField
		aria-label={t('library.genre')}
		options={genreOptions}
		bind:value={() => params.get('genre') ?? '', (v) => setParam('genre', v)}
	/>
	<SelectField
		aria-label={t('library.resolution')}
		options={[
			{ value: '', label: `${t('library.resolution')}: ${t('library.any')}` },
			...['2160p', '1080p', '720p', 'sd'].map((r) => ({ value: r, label: r === '2160p' ? '4K' : r.toUpperCase() }))
		]}
		bind:value={() => params.get('resolution') ?? '', (v) => setParam('resolution', v)}
	/>
	<SelectField
		aria-label={t('library.hdr')}
		options={[
			{ value: '', label: `${t('library.hdr')}: ${t('library.any')}` },
			{ value: 'dv', label: 'Dolby Vision' },
			{ value: 'hdr10plus', label: 'HDR10+' },
			{ value: 'hdr10', label: 'HDR10' },
			{ value: 'hlg', label: 'HLG' }
		]}
		bind:value={() => params.get('hdr') ?? '', (v) => setParam('hdr', v)}
	/>
	<SelectField
		aria-label={t('library.audioLang')}
		options={[{ value: '', label: `${t('library.audioLang')}: ${t('library.any')}` }, ...languageOptions()]}
		bind:value={() => params.get('audio_lang') ?? '', (v) => setParam('audio_lang', v)}
	/>
</div>

{#if items.length === 0}
	{#if filtered || kind !== 'all'}
		<EmptyState title={t('library.noResults')} />
	{:else}
		<EmptyState title={t('library.empty')} message={t('library.emptyHint')}>
			{#snippet icon()}<Clapperboard size={40} />{/snippet}
			{#if session.can(PERMISSIONS.libraryAdd)}<Button variant="primary" href="/admin/add">{t('nav.add')}</Button>{/if}
		</EmptyState>
	{/if}
{:else}
	<div class={POSTER_GRID}>
		{#each items as item (item.id)}
			<ItemPoster {item} />
		{/each}
	</div>
	{#if cursor}
		<div class="mt-10 flex justify-center">
			<Button loading={loadingMore} onclick={loadMore}>{t('library.loadMore')}</Button>
		</div>
	{/if}
{/if}
