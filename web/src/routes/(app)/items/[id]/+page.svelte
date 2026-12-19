<script lang="ts">
	import { candidateKey, sourceBody } from '#lib/metadata-sources.svelte.ts';
	import EditItemDialog from '#lib/components/EditItemDialog.svelte';
	import ExternalIdLinks from '#lib/components/ExternalIdLinks.svelte';
	import TmdbSearch from '#lib/components/TmdbSearch.svelte';
	import VersionCard from '#lib/components/VersionCard.svelte';
	import VersionPicker from '#lib/components/VersionPicker.svelte';
	import ItemCredits from '#lib/components/ItemCredits.svelte';
	import { liveReload } from '#lib/live.svelte.ts';
	import { session } from '#lib/session.ts';
	import ItemActions from '#lib/components/ItemActions.svelte';
	import ListButtons from '#lib/components/ListButtons.svelte';
	import WatchedButton from '#lib/components/WatchedButton.svelte';
	import { chosenSeasons } from '#lib/items.ts';
	import { LIBRARY_STAFF, PERMISSIONS, errorMessage, formatClock, formatRating, formatRuntime, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Dialog, EmptyState, MediaBadges, WatchState, confirm, toast } from '@kinovna/ui';
	import { ArrowLeft, ChevronRight, CircleAlert, FilePlus2, Film, Lock, LockOpen, Pencil, Play, RefreshCw, Replace, RotateCcw, Search, Star, Trash2, Tv } from '@lucide/svelte';
	import { afterNavigate, goto, invalidate, invalidateAll } from '$app/navigation';
	import type { PageProps } from './$types';

	type Summary = Schemas['ItemSummaryDto'];

	let { data }: PageProps = $props();

	// from `load`; local updates reassign them (deriveds are writable)
	let item = $derived(data.item);
	let seasons = $derived(data.seasons);
	let seasonId = $derived(data.seasonId);
	let episodes = $derived(data.episodes);

	// changes made elsewhere (watcher, jobs, other admins) show up without a reload
	liveReload(
		['item_updated', 'item_removed', 'file_added', 'file_status_changed', 'item_watched', 'item_unwatched', 'job_finished'],
		() => invalidate(`kinovna:item:${item.id}`),
		(e) =>
			e.item_id === item.id ||
			e.item_id === item.parent_id ||
			episodes.some((ep) => ep.id === e.item_id) ||
			item.versions.some((v) => v.id === e.file_id) ||
			(e.kind === 'job_finished' && e.job_kind !== 'refresh_metadata')
	);

	/** In-app page the title was opened from (library search, Home…): Back returns there with its search and scroll. */
	let cameFrom = $state.raw<URL | null>(null);
	afterNavigate(({ from }) => {
		if (from?.url && !from.url.pathname.startsWith('/items/')) cameFrom = from.url;
	});
	let cameFromSearch = $derived(cameFrom?.searchParams.get('q'));

	let editOpen = $state(false);
	let rematchOpen = $state(false);
	let rematchBusy = $state<string | null>(null);

	const BACK_LINK = 'mb-3 inline-flex items-center gap-1.5 self-start text-sm text-muted hover:text-accent';

	let canHaveFiles = $derived(item.kind === 'movie' || item.kind === 'episode');
	let backdrop = $derived(item.images.backdrop ?? item.images.still);
	let best = $derived(item.versions[0]);
	let resumeMs = $derived(item.user_data?.watched ? 0 : (item.user_data?.position_ms ?? 0));
	// a series or season counts as watched when no episode is left
	let watched = $derived(
		item.kind === 'series' || item.kind === 'season'
			? item.user_data?.unwatched_count === 0
			: (item.user_data?.watched ?? false)
	);

	let currentSeason = $derived(seasons.find((s) => s.id === seasonId));

	async function selectSeason(id: string) {
		seasonId = id;
		chosenSeasons.set(item.id, id);
		try {
			episodes = await unwrap(session.client.GET('/api/v1/items/{id}/children', { params: { path: { id } } }));
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	async function toggleLock() {
		const path = item.metadata_locked ? '/api/v1/admin/items/{id}/unlock' : '/api/v1/admin/items/{id}/lock';
		try {
			item = await unwrap(session.client.POST(path, { params: { path: { id: item.id } } }));
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	async function rematch(candidate: Schemas['TmdbCandidate']) {
		rematchBusy = candidateKey(candidate);
		try {
			await unwrap(
				session.client.PUT('/api/v1/admin/items/{id}/match', { params: { path: { id: item.id } }, body: sourceBody(candidate) })
			);
			rematchOpen = false;
			toast.success(t('common.saved'));
			await invalidateAll();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			rematchBusy = null;
		}
	}

	let refreshing = $state(false);
	/** The title has an ID at its metadata source (TMDB, ČSFD, IMDb...), so it can be refreshed and re-matched. */
	let matched = $derived(
		!!item.tmdb_id ||
			(!!item.metadata_source && item.metadata_source !== 'tmdb' && item.external_ids.some((e) => e.provider === item.metadata_source))
	);

	/** Queues a metadata refresh (TMDB or the item's source) and reloads the page as soon as the job has finished. */
	async function refresh() {
		refreshing = true;
		try {
			const { job_id } = await unwrap(
				session.client.POST('/api/v1/admin/items/{id}/refresh', { params: { path: { id: item.id } } })
			);
			toast.success(t('item.refreshQueued'));
			for (let i = 0; job_id && i < 60; i++) {
				await new Promise((resolve) => setTimeout(resolve, 2000));
				const jobs = await unwrap(session.client.GET('/api/v1/admin/jobs'));
				const job = jobs.find((j) => j.id === job_id);
				if (!job || job.status === 'done') break;
				if (job.status === 'failed') throw new Error(job.error ?? t('errors.unknown'));
			}
			await invalidateAll();
		} catch (e) {
			toast.error(e instanceof Error && !('status' in e) ? e.message : errorMessage(e));
		} finally {
			refreshing = false;
		}
	}

	async function remove() {
		const ok = await confirm({
			title: t('item.delete'),
			message: t('item.deleteConfirm', { title: item.title }),
			confirmLabel: t('common.delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/admin/items/{id}', { params: { path: { id: item.id } } }));
			toast.success(t('item.deleted'));
			await goto(item.parent_id ? `/items/${item.parent_id}` : '/', { invalidateAll: true });
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	function episodeLabel(e: Summary) {
		const n = e.episode_number_end ? `${e.episode_number}–${e.episode_number_end}` : e.episode_number;
		return t('item.episode', { number: n ?? '?' });
	}
</script>

<svelte:head><title>{item.title} · {session.serverName}</title></svelte:head>

<!-- hero -->
	<section class="relative -mx-4 -mt-8 mb-10 overflow-hidden md:-mx-8">
		{#if backdrop}
			<img src="{backdrop}&w=1920" alt="" class="absolute inset-0 size-full object-cover opacity-40" />
		{/if}
		<div class="absolute inset-0 bg-gradient-to-t from-bg via-bg/80 to-bg/30"></div>
		<div class="absolute inset-0 bg-gradient-to-r from-bg/90 to-transparent"></div>
		<div class="relative flex flex-col gap-8 px-4 pt-10 pb-10 md:flex-row md:px-8 md:pt-24">
			<div class="w-40 shrink-0 md:w-56">
				<div class="aspect-[2/3] overflow-hidden rounded-xl border border-line bg-surface-2 shadow-2xl">
					{#if item.images.poster}
						<img src="{item.images.poster}&w=400" alt="" class="size-full object-cover" />
					{:else}
						<div class="flex size-full items-center justify-center text-faint">
							{#if item.kind === 'series' || item.kind === 'season'}<Tv size={48} />{:else}<Film size={48} />{/if}
						</div>
					{/if}
				</div>
			</div>
			<div class="flex min-w-0 flex-1 flex-col justify-end">
				{#if item.series_id}
					<!-- the series (and for an episode the season) the item belongs to -->
					<nav class="mb-3 flex flex-wrap items-center gap-1.5 text-sm text-muted">
						<a href="/items/{item.series_id}" class="inline-flex items-center gap-1.5 font-medium text-text hover:text-accent">
							<ArrowLeft size={16} /><Tv size={16} />{item.series_title}
						</a>
						{#if item.kind === 'episode' && item.parent_id}
							<ChevronRight size={14} />
							<a href="/items/{item.parent_id}" class="hover:text-accent">{t('item.seasonLabel', { number: item.season_number ?? '?' })}</a>
						{/if}
					</nav>
				{:else if item.parent_id}
					<a href="/items/{item.parent_id}" class={BACK_LINK}><ArrowLeft size={16} />{t('common.back')}</a>
				{:else if cameFrom}
					<button type="button" class={BACK_LINK} onclick={() => history.back()}>
						<ArrowLeft size={16} />{cameFromSearch ? t('common.backToSearch', { query: cameFromSearch }) : t('common.back')}
					</button>
				{/if}
				<p class="text-xs font-semibold tracking-wider text-accent uppercase">
					{t(`item.kind.${item.kind}`)}
					{#if item.kind === 'episode'}· {t('item.seasonShort', { number: item.season_number ?? '?' })}{t('item.episodeShort', { number: item.episode_number ?? '?' })}{/if}
				</p>
				<h1 class="mt-2 text-3xl font-bold tracking-tight text-text md:text-5xl">{item.title}</h1>
				<p class="mt-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted">
					{#if item.rating != null}
						<span class="inline-flex items-center gap-1 font-semibold text-accent" title={t('item.ratingVotes', { count: item.rating_votes ?? 0 })}>
							<Star size={14} class="fill-current" />{formatRating(item.rating)}
						</span>
					{/if}
					{#if item.age_rating != null}<Badge>{t('item.ageBadge', { age: item.age_rating })}</Badge>{/if}
					{#if item.year}<span>{item.year}</span>{/if}
					{#if item.runtime_minutes}<span>{formatRuntime(item.runtime_minutes)}</span>{/if}
					{#if item.genres.length > 0}<span>{item.genres.join(', ')}</span>{/if}
					{#if item.original_title && item.original_title !== item.title}<span class="italic">{item.original_title}</span>{/if}
					{#if item.metadata_locked}<Badge><Lock size={12} />{t('item.locked')}</Badge>{/if}
				</p>
				{#if best}<div class="mt-4"><MediaBadges badges={best.badges} /></div>{/if}
				{#if item.external_ids.length > 0}<div class="mt-3"><ExternalIdLinks ids={item.external_ids} /></div>{/if}
				{#if item.overview}<p class="mt-5 max-w-3xl leading-relaxed text-text/90">{item.overview}</p>{/if}

				<div class="mt-6 flex flex-wrap items-center gap-2">
					{#if canHaveFiles && best}
						<Button variant="primary" size="lg" href="/watch/{item.id}">
							{#snippet icon()}<Play size={20} class="fill-current" />{/snippet}
							{resumeMs ? t('player.resumeFrom', { time: formatClock(resumeMs) }) : t('player.play')}
						</Button>
						{#if resumeMs}
							<Button size="lg" href="/watch/{item.id}?t=0">
								{#snippet icon()}<RotateCcw size={18} />{/snippet}
								{t('player.fromStart')}
							</Button>
						{/if}
						<VersionPicker itemId={item.id} versions={item.versions} selected={item.preferred_version_id ?? null} onchosen={() => invalidateAll()} />
					{/if}
					{#if canHaveFiles || item.kind === 'series' || item.kind === 'season'}
						<WatchedButton itemId={item.id} {watched} started={item.user_data?.started ?? false} />
					{/if}
					<ListButtons itemId={item.id} userData={item.user_data} />
					<ItemActions itemId={item.id} actions={data.actions} />
				</div>
				{#if item.user_data?.unwatched_count}
					<p class="mt-3 text-sm text-muted">{t('item.unwatched', { count: item.user_data.unwatched_count })}</p>
				{/if}

				{#if session.canAny(LIBRARY_STAFF)}
					<div class="mt-6 flex flex-wrap gap-2">
						{#if session.can(PERMISSIONS.libraryAdd) && (canHaveFiles || item.kind === 'series' || item.kind === 'season')}
							<Button variant={best ? 'secondary' : 'primary'} href="/items/{item.id}/sources">
								{#snippet icon()}<FilePlus2 size={16} />{/snippet}
								{t('item.addSources')}
							</Button>
						{/if}
						{#if session.can(PERMISSIONS.libraryEdit)}
						<Button onclick={() => (editOpen = true)}>
							{#snippet icon()}<Pencil size={16} />{/snippet}
							{t('item.editMetadata')}
						</Button>
						{/if}
						{#if session.can(PERMISSIONS.libraryEdit) && (item.kind === 'movie' || item.kind === 'series')}
							<Button onclick={() => (rematchOpen = true)}>
								{#snippet icon()}{#if matched}<Replace size={16} />{:else}<Search size={16} />{/if}{/snippet}
								{matched ? t('item.rematch') : t('item.matchTmdb')}
							</Button>
						{/if}
						{#if session.can(PERMISSIONS.libraryEdit) && (matched || item.kind === 'season' || item.kind === 'episode')}
							<Button variant="ghost" loading={refreshing} onclick={refresh}>
								{#snippet icon()}<RefreshCw size={16} />{/snippet}
								{t('item.refresh')}
							</Button>
						{/if}
						{#if session.can(PERMISSIONS.libraryEdit)}
						<Button variant="ghost" onclick={toggleLock}>
							{#snippet icon()}{#if item.metadata_locked}<LockOpen size={16} />{:else}<Lock size={16} />{/if}{/snippet}
							{item.metadata_locked ? t('item.unlock') : t('item.lock')}
						</Button>
						{/if}
						{#if session.can(PERMISSIONS.libraryDelete)}
						<Button variant="danger" onclick={remove}>
							{#snippet icon()}<Trash2 size={16} />{/snippet}
							{t('common.delete')}
						</Button>
						{/if}
					</div>
				{/if}
			</div>
		</div>
	</section>

	<ItemCredits cast={item.cast} crew={item.crew} />

	{#if item.kind === 'series' && seasons.length > 0}
		<div class="mb-5 flex flex-wrap items-center gap-2">
			{#each seasons as season (season.id)}
				<button
					class={[
						'rounded-full border px-4 py-1.5 text-sm font-medium transition-colors',
						seasonId === season.id ? 'border-accent bg-accent text-accent-ink' : 'border-line bg-surface-2 text-muted hover:text-text'
					]}
					onclick={() => selectSeason(season.id)}
				>
					{season.title}
				</button>
			{/each}
			{#if currentSeason}
				<div class="ml-auto flex flex-wrap gap-2">
					<WatchedButton
						itemId={currentSeason.id}
						watched={currentSeason.user_data?.unwatched_count === 0}
						started={currentSeason.user_data?.started ?? false}
						scope="season"
					/>
				</div>
			{/if}
		</div>
	{/if}

	{#if item.kind === 'series' || item.kind === 'season'}
		<h2 class="mb-4 text-lg font-semibold">{t('item.episodes')}</h2>
		<ul class="flex flex-col gap-2">
			{#each episodes as episode (episode.id)}
				<li>
					<a
						href="/items/{episode.id}"
						class={[
							'flex items-center gap-4 rounded-xl border border-line bg-surface p-3 transition-colors hover:border-accent/50',
							{ 'opacity-60': !episode.available }
						]}
					>
						<div class="relative aspect-video w-36 shrink-0 overflow-hidden rounded-lg bg-surface-2">
							{#if episode.images.still}<img src="{episode.images.still}&w=400" alt="" loading="lazy" class="size-full object-cover" />{/if}
							<WatchState progress={episode.user_data?.progress ?? null} watched={episode.user_data?.watched ?? false} />
						</div>
						<div class="min-w-0 flex-1">
							<p class="text-xs font-semibold text-accent">{episodeLabel(episode)}</p>
							<p class="truncate font-medium text-text">{episode.title}</p>
							<div class="mt-1.5"><MediaBadges badges={episode.badges} /></div>
						</div>
						{#if !episode.available}
							<Badge tone="danger"><CircleAlert size={12} />{t('item.missing')}</Badge>
						{/if}
					</a>
				</li>
			{:else}
				<li><EmptyState title={t('common.none')} /></li>
			{/each}
		</ul>
	{:else}
		<h2 class="mb-4 text-lg font-semibold">{t('item.versions')}</h2>
		<div class="flex flex-col gap-4">
			{#each item.versions as version (version.id)}
				<VersionCard {version} itemId={item.id} trackActions={data.trackActions} playHref={item.versions.length > 1 ? `/watch/${item.id}?file=${version.id}` : undefined} onchange={() => invalidateAll()} />
			{:else}
				<EmptyState title={t('item.noVersions')} message={t('item.noVersionsHint')}>
					{#if session.can(PERMISSIONS.libraryAdd)}<Button variant="primary" href="/items/{item.id}/sources">{t('item.addSources')}</Button>{/if}
				</EmptyState>
			{/each}
		</div>
	{/if}

	{#key item.id}
		<EditItemDialog {item} bind:open={editOpen} onsaved={(saved) => (item = saved)} />
	{/key}
	<Dialog bind:open={rematchOpen} title={matched ? t('item.rematch') : t('item.matchTmdb')} size="lg">
		<TmdbSearch
			kind={item.kind === 'series' ? 'tv' : 'movie'}
			fixedKind
			initialQuery={item.original_title ?? item.title}
			initialYear={item.year ?? null}
			autoSearch
			currentId={item.id}
			actionLabel={t('common.confirm')}
			busyKey={rematchBusy}
			library={false}
			onpick={rematch}
		/>
	</Dialog>
