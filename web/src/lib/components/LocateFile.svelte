<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Spinner } from '@kinovna/ui';
	import { FileVideo, Search } from '@lucide/svelte';

	/**
	 * Searches all storages for a missing file (by words from the folder and file name) and offers
	 * candidates; the chosen one is in `selected`. Best first: same content, same size.
	 */
	let {
		fileId,
		query: initial,
		selected = $bindable(null)
	}: { fileId: string; query: string; selected?: { root_id: string; rel_path: string } | null } = $props();

	type Result = Schemas['LocateResult'];

	// svelte-ignore state_referenced_locally
	let query = $state(initial);
	let result = $state<Result | null>(null);
	let searching = $state(false);
	let error = $state<string | null>(null);

	async function search(event?: SubmitEvent) {
		event?.preventDefault();
		if (!query.trim()) return;
		searching = true;
		error = null;
		selected = null;
		try {
			result = await unwrap(
				session.client.GET('/api/v1/admin/files/{id}/locate', { params: { path: { id: fileId }, query: { q: query } } })
			);
			// a single candidate with the same content: selected right away
			const sure = result.candidates.filter((c) => c.same_content === true);
			if (sure.length === 1) selected = { root_id: sure[0].root_id, rel_path: sure[0].rel_path };
		} catch (e) {
			error = errorMessage(e);
		} finally {
			searching = false;
		}
	}

	function isSelected(c: Schemas['Located']) {
		return selected?.root_id === c.root_id && selected.rel_path === c.rel_path;
	}

	// searches by the original file name right after opening
	void search();
</script>

<div class="flex flex-col gap-3">
	<form class="flex gap-2" onsubmit={search}>
		<label class="relative block flex-1">
			<Search size={14} class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-faint" />
			<input
				bind:value={query}
				aria-label={t('item.file.locateQuery')}
				placeholder={t('item.file.locateQuery')}
				class="h-9 w-full rounded-lg border border-line bg-surface-2 pr-3 pl-9 text-sm text-text placeholder:text-faint focus:border-accent focus:outline-none"
			/>
		</label>
		<Button type="submit" size="sm" loading={searching} disabled={!query.trim()}>{t('item.file.locate')}</Button>
	</form>
	<div class="h-72 overflow-y-auto rounded-xl border border-line bg-bg/60">
		{#if searching}
			<div class="flex h-full flex-col items-center justify-center gap-2 text-sm text-muted">
				<Spinner />{t('item.file.locating')}
			</div>
		{:else if error}
			<p class="p-4 text-sm text-danger">{error}</p>
		{:else if result}
			{#each result.candidates as c (`${c.root_id}/${c.rel_path}`)}
				<label
					class={[
						'flex items-start gap-3 px-4 py-2.5 text-sm',
						c.in_library ? 'opacity-60' : 'cursor-pointer hover:bg-surface-2',
						isSelected(c) && 'bg-accent/10'
					]}
				>
					<input
						type="radio"
						name="locate-{fileId}"
						class="mt-1 size-4 accent-[var(--color-accent)]"
						disabled={!!c.in_library}
						checked={isSelected(c)}
						onchange={() => (selected = { root_id: c.root_id, rel_path: c.rel_path })}
					/>
					<FileVideo size={16} class="mt-0.5 shrink-0 text-muted" />
					<span class="min-w-0 flex-1">
						<span class="block break-all text-text">{c.root_name}/{c.rel_path}</span>
						<span class="mt-0.5 flex flex-wrap items-center gap-1.5 text-xs text-faint">
							{formatBytes(c.size)}
							{#if c.in_library}<Badge>{t('item.file.belongsTo', { title: c.in_library })}</Badge>
							{:else if c.same_content}<Badge tone="success">{t('item.file.sameContent')}</Badge>
							{:else if c.same_size}<Badge tone="accent">{t('item.file.sameSize')}</Badge>{/if}
						</span>
					</span>
				</label>
			{:else}
				<p class="p-4 text-sm text-muted">{t('item.file.locateNone')}</p>
			{/each}
			{#if !result.complete}<p class="px-4 py-2 text-xs text-muted">{t('item.file.locatePartial')}</p>{/if}
		{/if}
	</div>
</div>
