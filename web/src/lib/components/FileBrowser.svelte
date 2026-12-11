<script lang="ts">
	import { session } from '#lib/session.ts';
	import { ApiError, errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Spinner } from '@kinovna/ui';
	import { ArrowUp, Captions, FileVideo, Folder, FolderCheck, Search } from '@lucide/svelte';

	/**
	 * Browses a storage root and selects files (relative paths): video files or whole folders,
	 * or subtitle and audio files (`files = 'tracks'`). `single` allows exactly one file.
	 */
	let {
		rootId,
		selected = $bindable([]),
		files = 'video',
		start = '',
		single = false
	}: { rootId: string; selected?: string[]; files?: 'video' | 'tracks'; start?: string; single?: boolean } = $props();
	let folders = $derived(files === 'video' && !single);

	let listing = $state.raw<Schemas['BrowseResponse'] | null>(null);
	let loading = $state(false);
	let error = $state<string | null>(null);
	/** The folder we are currently trying to open (even if it cannot be loaded). */
	let current = $state('');

	/** `a/b/c` -> `a/b`, root -> `null`. */
	function parentOf(path: string): string | null {
		if (path === '') return null;
		const i = path.lastIndexOf('/');
		return i < 0 ? '' : path.slice(0, i);
	}

	async function open(path: string) {
		loading = true;
		error = null;
		filter = '';
		limit = PAGE;
		current = path;
		try {
			listing = await unwrap(
				session.client.GET('/api/v1/admin/roots/{id}/browse', { params: { path: { id: rootId }, query: { path, files } } })
			);
		} catch (e) {
			// the folder disappeared (moved file): the nearest parent that exists
			const parent = parentOf(path);
			if (e instanceof ApiError && e.status === 404 && parent !== null) {
				await open(parent);
				return;
			}
			listing = null;
			error = errorMessage(e);
		} finally {
			loading = false;
		}
	}

	let up = $derived(listing ? (listing.parent ?? null) : parentOf(current));

	/** Filter for items of the open folder (ignores diacritics and case). */
	let filter = $state('');
	const fold = (text: string) => text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
	let entries = $derived.by(() => {
		const words = fold(filter).split(/\s+/).filter(Boolean);
		const all = listing?.entries ?? [];
		return words.length ? all.filter((e) => words.every((w) => fold(e.name).includes(w))) : all;
	});
	/** Rows rendered at once: a folder with thousands of titles (Movies) would freeze the browser. */
	const PAGE = 200;
	let limit = $state(PAGE);
	let shown = $derived(entries.slice(0, limit));
	/** Selection as a set (checked lookups for every row). */
	let chosen = $derived(new Set(selected));

	// the parent re-creates this component per root (`{#key rootId}`)
	// svelte-ignore state_referenced_locally
	open(start);

	function toggle(path: string) {
		if (single) selected = selected.includes(path) ? [] : [path];
		else selected = selected.includes(path) ? selected.filter((p) => p !== path) : [...selected, path];
	}
</script>

<div class="flex flex-col gap-3">
	<div class="flex items-center gap-2">
		<Button size="sm" variant="ghost" disabled={up === null} onclick={() => up !== null && open(up)}>
			{#snippet icon()}<ArrowUp size={16} />{/snippet}
			{t('sources.up')}
		</Button>
		<code class="flex-1 truncate rounded-lg bg-surface-2 px-3 py-1.5 text-xs text-muted">/{listing?.path ?? current}</code>
		{#if folders && listing && listing.path !== ''}
			<Button size="sm" onclick={() => listing && toggle(listing.path)}>
				{#snippet icon()}<FolderCheck size={16} />{/snippet}
				{t('sources.selectFolder')}
			</Button>
		{/if}
	</div>
	<label class="relative block">
		<Search size={14} class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-faint" />
		<input
			bind:value={filter}
			placeholder={t('sources.filter')}
			aria-label={t('sources.filter')}
			class="h-9 w-full rounded-lg border border-line bg-surface-2 pr-3 pl-9 text-sm text-text placeholder:text-faint focus:border-accent focus:outline-none"
		/>
	</label>
	<div class={[folders ? 'h-80' : 'h-60', 'overflow-y-auto rounded-xl border border-line bg-bg/60']}>
		{#if loading}
			<div class="flex h-full items-center justify-center text-accent"><Spinner /></div>
		{:else if error}
			<p class="p-4 text-sm text-danger">{error}</p>
		{:else if listing}
			{#each shown as entry (entry.rel_path)}
				{#if entry.kind === 'dir'}
					<div class="flex items-center gap-3 px-4 py-2 hover:bg-surface-2">
						{#if folders}
							<input
								type="checkbox"
								class="size-4 accent-[var(--color-accent)]"
								checked={chosen.has(entry.rel_path)}
								onchange={() => toggle(entry.rel_path)}
								aria-label={t('sources.selectFolder')}
							/>
						{/if}
						<button type="button" class="flex flex-1 items-center gap-3 text-left text-sm text-text" onclick={() => open(entry.rel_path)}>
							<Folder size={16} class="shrink-0 text-accent" />
							<span class="truncate">{entry.name}</span>
						</button>
					</div>
				{:else}
					<label class={['flex items-center gap-3 px-4 py-2 text-sm hover:bg-surface-2', entry.in_library ? 'opacity-60' : 'cursor-pointer']}>
						<input
							type="checkbox"
							class="size-4 accent-[var(--color-accent)]"
							disabled={single && entry.in_library}
							checked={chosen.has(entry.rel_path)}
							onchange={() => toggle(entry.rel_path)}
						/>
						{#if folders}<FileVideo size={16} class="shrink-0 text-muted" />{:else}<Captions size={16} class="shrink-0 text-muted" />{/if}
						<span class="flex-1 truncate text-text">{entry.name}</span>
						{#if entry.in_library}<Badge tone="success">{t('sources.inLibrary')}</Badge>{/if}
						<span class="text-xs text-faint">{formatBytes(entry.size)}</span>
					</label>
				{/if}
			{:else}
				<p class="p-4 text-sm text-muted">{t('common.none')}</p>
			{/each}
			{#if entries.length > shown.length}
				<div class="flex items-center justify-between gap-3 border-t border-line px-4 py-3 text-xs text-muted">
					{t('sources.limited', { shown: shown.length, total: entries.length })}
					<Button size="sm" variant="ghost" onclick={() => (limit += PAGE)}>{t('sources.showMore')}</Button>
				</div>
			{/if}
		{/if}
	</div>
</div>
