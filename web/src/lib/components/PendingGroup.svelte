<script lang="ts" module>
	import type { Schemas } from '@kinovna/core';

	export type Pending = Schemas['PendingDto'];
	export type Candidate = Schemas['TmdbCandidate'];

	/** Files of one title (a movie, or episodes of one series) found in one storage folder. */
	export interface PendingGroup {
		key: string;
		rootId: string;
		rootName: string;
		title: string;
		year: number | null;
		kind: 'movie' | 'series';
		suggestion: Candidate | null;
		files: Pending[];
	}

	function isSeries(p: Pending): boolean {
		return p.suggestion?.kind === 'series' || p.parsed?.kind === 'episode' || p.parsed?.season != null;
	}

	/** Groups found files by suggested TMDB title, or by the parsed title when there is none. */
	export function groupPending(files: Pending[]): PendingGroup[] {
		const groups: Record<string, PendingGroup> = {};
		for (const file of files) {
			const kind = isSeries(file) ? 'series' : 'movie';
			const title = file.suggestion?.title ?? file.parsed?.title ?? file.file_name;
			const year = file.suggestion?.year ?? (kind === 'movie' ? file.parsed?.year : null) ?? null;
			const identity = file.suggestion
				? `src:${file.suggestion.provider || 'tmdb'}:${file.suggestion.external_id || file.suggestion.tmdb_id}`
				: `name:${title.toLowerCase()}:${year ?? ''}`;
			const key = `${file.root_id}|${kind}|${identity}`;
			groups[key] ??= { key, rootId: file.root_id, rootName: file.root_name, title, year, kind, suggestion: file.suggestion ?? null, files: [] };
			groups[key].files.push(file);
		}
		const list = Object.values(groups);
		for (const group of list) group.files.sort((a, b) => a.rel_path.localeCompare(b.rel_path));
		return list.sort((a, b) => a.title.localeCompare(b.title));
	}
</script>

<script lang="ts">
	import ServerPath from '#lib/components/ServerPath.svelte';
	import { formatBytes, t } from '@kinovna/core';
	import { Badge, Button } from '@kinovna/ui';
	import { Ban, Film, FolderOpen, Plus, RotateCcw, Search, Tv } from '@lucide/svelte';

	let {
		group,
		busy = false,
		onadd,
		onchoose,
		ondismiss,
		onrestore
	}: {
		group: PendingGroup;
		busy?: boolean;
		/** Add with the suggested title. */
		onadd: () => void;
		/** Pick a different title. */
		onchoose: () => void;
		ondismiss: (files: Pending[]) => void;
		onrestore: (file: Pending) => void;
	} = $props();

	let waiting = $derived(group.files.filter((f) => !f.dismissed));

	function episodeLabel(file: Pending): string | null {
		const p = file.parsed;
		if (p?.season == null || p.episode == null) return null;
		const pad = (n: number) => String(n).padStart(2, '0');
		return t('pending.episode', { season: pad(p.season), episode: pad(p.episode) });
	}
</script>

<article class="flex gap-4 rounded-2xl border border-line bg-surface p-4">
	<div class="hidden aspect-[2/3] w-20 shrink-0 overflow-hidden rounded-lg bg-surface-2 sm:block">
		{#if group.suggestion?.poster_url}
			<img src={group.suggestion.poster_url} alt="" loading="lazy" class="size-full object-cover" />
		{:else}
			<div class="flex size-full items-center justify-center text-faint">
				{#if group.kind === 'series'}<Tv size={28} />{:else}<Film size={28} />{/if}
			</div>
		{/if}
	</div>

	<div class="min-w-0 flex-1">
		<div class="flex flex-wrap items-center gap-2">
			<h3 class="font-semibold text-text">{group.title}</h3>
			{#if group.year}<span class="text-sm text-muted">{group.year}</span>{/if}
			<Badge>{t(`item.kind.${group.kind}`)}</Badge>
			{#if group.suggestion?.existing_item_id}<Badge tone="success">{t('pending.inLibrary')}</Badge>{/if}
		</div>
		<p class="mt-1 flex items-center gap-1.5 text-xs text-faint">
			<FolderOpen size={12} />{group.rootName} · {t('pending.files', { count: group.files.length })}
		</p>
		{#if !group.suggestion}
			<p class="mt-1 text-xs text-muted">{t('pending.noSuggestion')}</p>
		{/if}

		<ul class="mt-3 flex flex-col gap-1">
			{#each group.files as file (file.id)}
				<li class={['group flex items-center gap-2 rounded-lg bg-surface-2 px-3 py-1.5 text-sm', { 'opacity-50': file.dismissed }]}>
					{#if episodeLabel(file)}<span class="font-mono text-xs text-accent">{episodeLabel(file)}</span>{/if}
					<ServerPath class="flex-1" fullPath={file.full_path} rootId={file.root_id} relPath={file.rel_path} />
					<span class="shrink-0 text-xs text-faint">{formatBytes(file.size)}</span>
					{#if file.dismissed}
						<button class="rounded p-1 text-faint hover:text-text" title={t('pending.restore')} aria-label={t('pending.restore')} onclick={() => onrestore(file)}>
							<RotateCcw size={14} />
						</button>
					{:else}
						<button
							class="rounded p-1 text-faint opacity-0 group-hover:opacity-100 hover:text-danger focus:opacity-100"
							title={t('pending.dismiss')}
							aria-label={t('pending.dismiss')}
							onclick={() => ondismiss([file])}
						>
							<Ban size={14} />
						</button>
					{/if}
				</li>
			{/each}
		</ul>

		{#if waiting.length > 0}
			<div class="mt-3 flex flex-wrap gap-2">
				{#if group.suggestion}
					<Button size="sm" variant="primary" loading={busy} onclick={onadd}>
						{#snippet icon()}<Plus size={16} />{/snippet}
						{group.suggestion.existing_item_id ? t('pending.addExisting') : t('pending.add')}
					</Button>
				{/if}
				<Button size="sm" variant={group.suggestion ? 'secondary' : 'primary'} disabled={busy} onclick={onchoose}>
					{#snippet icon()}<Search size={16} />{/snippet}
					{t('pending.chooseTitle')}
				</Button>
				<Button size="sm" variant="ghost" disabled={busy} onclick={() => ondismiss(waiting)}>
					{#snippet icon()}<Ban size={16} />{/snippet}
					{waiting.length > 1 ? t('pending.dismissAll') : t('pending.dismiss')}
				</Button>
			</div>
		{/if}
	</div>
</article>
