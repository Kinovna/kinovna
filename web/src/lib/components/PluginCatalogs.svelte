<script lang="ts">
	import { ApiError, errorMessage, t } from '@kinovna/core';
	import { Button, Card, TextField, toast } from '@kinovna/ui';
	import { Plus, Trash2 } from '@lucide/svelte';

	interface Row {
		key: number;
		name: string;
		url: string;
	}

	/** Plugin catalogs (`plugins.catalogs`): name and URL of each index.json. */
	let {
		catalogs,
		onsave
	}: { catalogs: Record<string, string>; onsave: (catalogs: Record<string, string>) => Promise<void> } = $props();

	let next = 0;
	/** Editable rows; reset when the saved catalogs change. */
	let rows = $derived.by(() => {
		const list = $state<Row[]>(Object.entries(catalogs).map(([name, url]) => ({ key: next++, name, url })));
		return list;
	});
	let saving = $state(false);

	let changed = $derived(
		JSON.stringify(Object.fromEntries(rows.filter((r) => r.name.trim()).map((r) => [r.name.trim(), r.url.trim()]))) !==
			JSON.stringify(catalogs)
	);

	async function save() {
		saving = true;
		try {
			await onsave(Object.fromEntries(rows.filter((r) => r.name.trim() && r.url.trim()).map((r) => [r.name.trim(), r.url.trim()])));
			toast.success(t('plugins.catalogsSaved'));
		} catch (e) {
			toast.error(e instanceof ApiError && e.errors.length > 0 ? e.errors[0].message : errorMessage(e));
		} finally {
			saving = false;
		}
	}
</script>

<Card title={t('plugins.catalogs')} description={t('plugins.catalogsHint')}>
	<div class="flex flex-col gap-3">
		{#each rows as row, i (row.key)}
			<div class="flex items-end gap-2">
				<div class="w-40 shrink-0"><TextField label={t('plugins.catalogName')} bind:value={row.name} /></div>
				<div class="min-w-0 flex-1">
					<TextField label={t('plugins.catalogUrl')} type="url" placeholder="https://…/index.json" bind:value={row.url} />
				</div>
				<Button variant="ghost" aria-label={t('common.remove')} onclick={() => rows.splice(i, 1)}>
					{#snippet icon()}<Trash2 size={16} />{/snippet}
				</Button>
			</div>
		{/each}
		<div class="flex flex-wrap justify-between gap-2">
			<Button variant="ghost" onclick={() => rows.push({ key: next++, name: '', url: '' })}>
				{#snippet icon()}<Plus size={16} />{/snippet}
				{t('plugins.addCatalog')}
			</Button>
			<Button variant="primary" loading={saving} disabled={!changed} onclick={save}>{t('common.save')}</Button>
		</div>
	</div>
</Card>
