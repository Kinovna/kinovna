<script lang="ts">
	import StatTile from '#lib/components/StatTile.svelte';
	import type { Pending, PendingGroup } from '#lib/components/PendingGroup.svelte';
	import { formatBytes, i18n, t } from '@kinovna/core';
	import { Clapperboard, FileVideo, Film, FolderInput, HardDrive, SearchX, Tv } from '@lucide/svelte';

	/**
	 * Quick numbers of the Found files queue: what waits, how much of it are movies and series,
	 * how much belongs to titles already in the library and what needs choosing by hand.
	 * Storage chips filter the queue to one folder (`?root=`).
	 */
	let {
		files,
		groups,
		moved,
		rootId = null
	}: {
		/** Waiting files (without dismissed ones). */
		files: Pending[];
		groups: PendingGroup[];
		/** Moved library files waiting for a path update. */
		moved: number;
		/** Active storage filter. */
		rootId?: string | null;
	} = $props();

	let number = $derived(new Intl.NumberFormat(i18n.locale));
	let size = $derived(files.reduce((sum, f) => sum + f.size, 0));
	let movies = $derived(groups.filter((g) => g.kind === 'movie').length);
	let series = $derived(groups.filter((g) => g.kind === 'series').length);
	let toExisting = $derived(groups.filter((g) => g.suggestion?.existing_item_id).length);
	let manual = $derived(groups.filter((g) => !g.suggestion).length);
	/** Waiting files per storage folder (largest first). */
	let roots = $derived.by(() => {
		const counts: Record<string, { id: string; name: string; count: number }> = {};
		for (const f of files) {
			counts[f.root_id] ??= { id: f.root_id, name: f.root_name, count: 0 };
			counts[f.root_id].count++;
		}
		return Object.values(counts).sort((a, b) => b.count - a.count);
	});
</script>

<section class="mb-8" aria-label={t('pending.overview.title')}>
	<div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3 2xl:grid-cols-6">
		<StatTile label={t('pending.overview.files', { size: formatBytes(size) })} value={number.format(files.length)} icon={FileVideo} />
		<StatTile label={t('pending.overview.movies')} value={number.format(movies)} icon={Film} />
		<StatTile label={t('pending.overview.series')} value={number.format(series)} icon={Tv} />
		<StatTile label={t('pending.overview.toExisting')} value={number.format(toExisting)} icon={Clapperboard} />
		<StatTile label={t('pending.overview.manual')} value={number.format(manual)} icon={SearchX} tone={manual > 0 ? 'warning' : 'default'} />
		{#if moved > 0}
			<StatTile label={t('pending.overview.moved')} value={number.format(moved)} icon={FolderInput} tone="warning" />
		{/if}
	</div>
	{#if roots.length > 1 || rootId}
		<div class="mt-3 flex flex-wrap items-center gap-2 text-sm">
			<a
				href="/admin/pending"
				class={[
					'rounded-full border px-3 py-1 transition-colors',
					rootId ? 'border-line text-muted hover:border-accent hover:text-text' : 'border-accent bg-accent/12 text-accent'
				]}
			>
				{t('pending.overview.allRoots')}
			</a>
			{#each roots as root (root.id)}
				<a
					href="/admin/pending?root={root.id}"
					class={[
						'inline-flex items-center gap-1.5 rounded-full border px-3 py-1 transition-colors',
						rootId === root.id ? 'border-accent bg-accent/12 text-accent' : 'border-line text-muted hover:border-accent hover:text-text'
					]}
				>
					<HardDrive size={14} />{root.name}
					<span class="tabular-nums text-faint">{number.format(root.count)}</span>
				</a>
			{/each}
		</div>
	{/if}
</section>
