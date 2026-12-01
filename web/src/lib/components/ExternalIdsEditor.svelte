<script lang="ts" module>
	export interface IdRow {
		key: number;
		provider: string;
		id: string;
	}

	let next = 0;

	export function idRows(ids: { provider: string; id: string }[]): IdRow[] {
		return ids.filter((i) => i.provider !== 'tmdb').map((i) => ({ key: next++, provider: i.provider, id: i.id }));
	}

	export function newRow(): IdRow {
		return { key: next++, provider: '', id: '' };
	}

	/** Changes for `PATCH external_ids`: new and edited ids, removed providers as `null`. */
	export function idChanges(original: IdRow[], rows: IdRow[]): Record<string, string | null> {
		const out: Record<string, string | null> = {};
		const current = new Map(
			rows.filter((r) => r.provider.trim() && r.id.trim()).map((r) => [r.provider.trim().toLowerCase(), r.id.trim()])
		);
		for (const r of original) if (!current.has(r.provider)) out[r.provider] = null;
		for (const [provider, id] of current) {
			if (original.find((r) => r.provider === provider)?.id !== id) out[provider] = id;
		}
		return out;
	}
</script>

<script lang="ts">
	import { KNOWN_PROVIDERS, providerName } from '#lib/external-ids.ts';
	import { t } from '@kinovna/core';
	import { Button, TextField } from '@kinovna/ui';
	import { confirm } from '@kinovna/ui';
	import { Plus, Trash2 } from '@lucide/svelte';

	/**
	 * Edits external ids of a title. TMDB changes only through Change match; it can be removed
	 * (a title TMDB deleted: refresh from TMDB then skips it). `tmdb = null` after removal.
	 */
	let { rows = $bindable(), tmdb = $bindable(null) }: { rows: IdRow[]; tmdb?: string | null } = $props();

	async function removeTmdb() {
		const ok = await confirm({
			title: t('item.removeTmdb'),
			message: t('item.removeTmdbConfirm'),
			confirmLabel: t('common.remove'),
			danger: true
		});
		if (ok) tmdb = null;
	}

	const listId = $props.id();
</script>

<div class="flex flex-col gap-3">
	{#if tmdb}
		<div class="flex items-center gap-2 text-sm text-muted">
			<span class="font-medium text-text">TMDB</span> <span class="font-mono">{tmdb}</span>
			<Button size="sm" variant="ghost" aria-label={t('item.removeTmdb')} title={t('item.removeTmdb')} onclick={removeTmdb}>
				{#snippet icon()}<Trash2 size={14} />{/snippet}
			</Button>
		</div>
	{/if}
	{#each rows as row, i (row.key)}
		<div class="flex items-end gap-2">
			<div class="w-36 shrink-0">
				<TextField label={t('item.provider')} list={listId} bind:value={row.provider} placeholder="imdb" />
			</div>
			<div class="min-w-0 flex-1"><TextField label={providerName(row.provider || 'ID')} bind:value={row.id} /></div>
			<Button variant="ghost" aria-label={t('common.remove')} onclick={() => rows.splice(i, 1)}>
				{#snippet icon()}<Trash2 size={16} />{/snippet}
			</Button>
		</div>
	{/each}
	<datalist id={listId}>
		{#each KNOWN_PROVIDERS as provider (provider)}<option value={provider}>{providerName(provider)}</option>{/each}
	</datalist>
	<div>
		<Button size="sm" variant="ghost" onclick={() => rows.push(newRow())}>
			{#snippet icon()}<Plus size={16} />{/snippet}
			{t('item.addExternalId')}
		</Button>
	</div>
	<p class="text-xs text-muted">{t('item.externalIdsHint')}</p>
</div>
