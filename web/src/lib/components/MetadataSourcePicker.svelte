<script lang="ts">
	import { metadataSources } from '#lib/metadata-sources.svelte.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, SelectField, confirm, toast } from '@kinovna/ui';
	import { RefreshCw } from '@lucide/svelte';
	import { invalidateAll } from '$app/navigation';

	/**
	 * Metadata source of a title (where it is refreshed from): switches to another source for which the title already has an ID
	 * (TMDB, ČSFD, IMDb...), without searching. Metadata is overwritten from the new source immediately.
	 */
	let { item, onswitched }: { item: Schemas['ItemDto']; onswitched: () => void } = $props();

	function loadSources(_node: HTMLElement) {
		void metadataSources.load();
	}

	/** Title ID at the source (TMDB from the column, others from external IDs). */
	function idAt(provider: string): string | null {
		if (provider === 'tmdb') return item.tmdb_id?.toString() ?? null;
		return item.external_ids.find((e) => e.provider === provider)?.id ?? null;
	}

	let current = $derived(item.metadata_source ?? 'tmdb');
	let options = $derived.by(() => {
		const list = metadataSources.list.filter((s) => idAt(s.id) !== null).map((s) => ({ value: s.id, label: s.name }));
		// a copy from another server (Jellyfin) is not a metadata source, but it is current
		if (!list.some((o) => o.value === current)) list.unshift({ value: current, label: t('item.metadataSource.copy', { name: current }) });
		return list;
	});

	// svelte-ignore state_referenced_locally
	let chosen = $state(item.metadata_source ?? 'tmdb');
	let busy = $state(false);
	let sourceName = $derived(metadataSources.list.find((s) => s.id === chosen)?.name ?? chosen);

	async function switchSource() {
		const id = idAt(chosen);
		if (!id) return;
		const ok = await confirm({
			title: t('item.metadataSource.switchTitle'),
			message: t('item.metadataSource.switchConfirm', { source: sourceName })
		});
		if (!ok) return;
		busy = true;
		try {
			const body = chosen === 'tmdb' ? { tmdb_id: Number(id) } : { provider: chosen, external_id: id };
			await unwrap(session.client.PUT('/api/v1/admin/items/{id}/match', { params: { path: { id: item.id } }, body }));
			toast.success(t('item.metadataSource.switched', { source: sourceName }));
			onswitched();
			await invalidateAll();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

<div class="flex flex-col gap-2" {@attach loadSources}>
	<div class="flex flex-wrap items-end gap-3">
		<div class="min-w-48 flex-1">
			<SelectField label={t('item.metadataSource.label')} {options} bind:value={chosen} />
		</div>
		<Button variant="secondary" disabled={chosen === current || idAt(chosen) === null} loading={busy} onclick={switchSource}>
			{#snippet icon()}<RefreshCw size={16} />{/snippet}
			{t('item.metadataSource.switch')}
		</Button>
	</div>
	<p class="text-xs text-muted">{t('item.metadataSource.hint')}</p>
</div>
