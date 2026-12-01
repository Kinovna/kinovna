<script lang="ts">
	import AttentionDialog from '#lib/components/AttentionDialog.svelte';
	import ItemPoster from '#lib/components/ItemPoster.svelte';
	import StatTile from '#lib/components/StatTile.svelte';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, formatBytes, formatClock, t } from '@kinovna/core';
	import { Badge, Card, Carousel, EmptyState, PageHeader } from '@kinovna/ui';
	import {
		CircleAlert,
		Clapperboard,
		Database,
		Film,
		Globe,
		ListVideo,
		MonitorPlay,
		ScanSearch,
		Sparkles,
		TriangleAlert,
		Tv,
		Users
	} from '@lucide/svelte';
	import { invalidate } from '$app/navigation';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let o = $derived(data.overview);
	let number = new Intl.NumberFormat();
	/** Open notification details. */
	let details = $state<'jobs' | 'files' | null>(null);
	let maxResolution = $derived(Math.max(1, ...o.library.by_resolution.map((r) => r.files)));

	/** Live overview: refreshes every 15 s while the page is open. */
	function refresh(_node: HTMLElement) {
		const timer = setInterval(() => void invalidate('kinovna:overview'), 15_000);
		return () => clearInterval(timer);
	}

	function resolutionLabel(resolution: string | null | undefined): string {
		if (!resolution) return t('overview.unknown');
		return resolution === '2160p' ? '4K' : resolution === '4320p' ? '8K' : resolution.toUpperCase();
	}
</script>

<svelte:head><title>{t('overview.title')} · {session.serverName}</title></svelte:head>

<div {@attach refresh}>
	<PageHeader title={t('overview.title')} description={t('overview.description', { version: o.version })} />

	<Card title={t('overview.nowPlaying')} class="mb-6">
		{#if o.now_playing.length > 0}
			<ul class="flex flex-col divide-y divide-line">
				{#each o.now_playing as play (`${play.username}-${play.item.id}`)}
					{@const progress = play.duration_ms ? Math.min(1, play.position_ms / play.duration_ms) : null}
					<li class="flex items-center gap-4 py-3">
						{#if play.item.images.poster}
							<img src="{play.item.images.poster}&w=200" alt="" class="h-16 w-11 shrink-0 rounded-md object-cover" />
						{:else}
							<div class="flex h-16 w-11 shrink-0 items-center justify-center rounded-md bg-surface-2 text-faint"><Film size={18} /></div>
						{/if}
						<div class="min-w-0 flex-1">
							<a href="/items/{play.item.id}" class="truncate font-medium text-text hover:text-accent">{play.item.title}</a>
							<p class="truncate text-xs text-muted">
								{play.username}{#if play.device} · {play.device}{/if}
							</p>
							{#if progress !== null}
								<div class="mt-2 flex items-center gap-2">
									<div class="h-1 flex-1 overflow-hidden rounded-full bg-surface-3">
										<div class="h-full bg-accent" style:width="{progress * 100}%"></div>
									</div>
									<span class="shrink-0 text-xs text-faint tabular-nums">
										{formatClock(play.position_ms)} / {formatClock(play.duration_ms ?? 0)}
									</span>
								</div>
							{/if}
						</div>
						<Badge tone={play.delivery === 'hls' ? 'accent' : 'info'}>
							{play.delivery === 'hls' ? t('overview.deliveryHls') : t('overview.deliveryDirect')}
						</Badge>
					</li>
				{/each}
			</ul>
		{:else}
			<EmptyState title={t('overview.nobodyWatching')}>
				{#snippet icon()}<MonitorPlay size={32} />{/snippet}
			</EmptyState>
		{/if}
	</Card>

	{#if o.pending > 0 || o.failed_jobs_day > 0 || o.library.missing_files > 0}
		<div class="mb-6 grid gap-3 sm:grid-cols-3">
			{#if o.pending > 0}
				<StatTile label={t('overview.pending')} value={number.format(o.pending)} icon={ScanSearch} href="/admin/pending" tone="warning" />
			{/if}
			{#if o.failed_jobs_day > 0}
				<StatTile label={t('overview.failedJobs')} value={number.format(o.failed_jobs_day)} icon={TriangleAlert} onclick={() => (details = 'jobs')} tone="warning" />
			{/if}
			{#if o.library.missing_files > 0}
				<StatTile label={t('overview.missingFiles')} value={number.format(o.library.missing_files)} icon={CircleAlert} onclick={() => (details = 'files')} tone="warning" />
			{/if}
		</div>
	{/if}

	<div class="mb-6 grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
		<StatTile label={t('overview.movies')} value={number.format(o.library.movies)} icon={Film} href="/library?kind=movie" />
		<StatTile label={t('overview.series')} value={number.format(o.library.series)} icon={Tv} href="/library?kind=series" />
		<StatTile label={t('overview.episodes')} value={number.format(o.library.episodes)} icon={ListVideo} />
		<StatTile label={t('overview.files')} value={number.format(o.library.files)} icon={Clapperboard} />
		<StatTile label={t('overview.size')} value={formatBytes(o.library.total_size)} icon={Database} />
		<StatTile label={t('overview.hdr')} value={number.format(o.library.hdr_files)} icon={Sparkles} />
		<StatTile label={t('overview.remote')} value={number.format(o.library.remote_files)} icon={Globe} />
		<StatTile
			label={t('overview.users', { active: o.active_users_week })}
			value={number.format(o.users)}
			icon={Users}
			href={session.can(PERMISSIONS.usersManage) ? '/admin/users' : null}
		/>
	</div>

	{#if o.library.by_resolution.length > 0}
		<Card title={t('overview.byResolution')} class="mb-6">
			<ul class="flex flex-col gap-2">
				{#each o.library.by_resolution as r (r.resolution ?? 'unknown')}
					<li class="flex items-center gap-3 text-sm">
						<span class="w-16 shrink-0 text-muted">{resolutionLabel(r.resolution)}</span>
						<div class="h-2 flex-1 overflow-hidden rounded-full bg-surface-2">
							<div class="h-full rounded-full bg-accent/80" style:width="{(r.files / maxResolution) * 100}%"></div>
						</div>
						<span class="w-12 shrink-0 text-right text-text tabular-nums">{number.format(r.files)}</span>
					</li>
				{/each}
			</ul>
		</Card>
	{/if}

	{#if o.recently_added.length > 0}
		<section class="mb-6">
			<h2 class="mb-3 text-lg font-semibold text-text">{t('overview.recentlyAdded')}</h2>
			<Carousel label={t('overview.recentlyAdded')} previousLabel={t('common.previous')} nextLabel={t('common.next')}>
				{#each o.recently_added as item (item.id)}
					<div class="w-36 shrink-0"><ItemPoster {item} /></div>
				{/each}
			</Carousel>
		</section>
	{/if}
</div>

{#if details}<AttentionDialog bind:show={details} onchange={() => void invalidate('kinovna:overview')} />{/if}
