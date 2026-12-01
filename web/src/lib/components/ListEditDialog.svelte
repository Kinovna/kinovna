<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, TextField, toast } from '@kinovna/ui';

	/** Creates a custom list (`list` empty) or edits its name and description (sharing: ShareListDialog). */
	let {
		list = null,
		open = $bindable(false),
		onsaved
	}: { list?: Schemas['ListDto'] | null; open?: boolean; onsaved: (list: Schemas['ListDto']) => void } = $props();

	// svelte-ignore state_referenced_locally
	let form = $state({
		name: list?.name ?? '',
		description: list?.description ?? ''
	});
	let busy = $state(false);

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		const body = { name: form.name, description: form.description };
		try {
			const saved = list
				? await unwrap(session.client.PATCH('/api/v1/lists/{id}', { params: { path: { id: list.id } }, body }))
				: await unwrap(session.client.POST('/api/v1/me/lists', { body }));
			open = false;
			onsaved(saved);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

<Dialog bind:open title={list ? t('lists.edit') : t('lists.newList')} size="sm">
	<form id="list-form" class="flex flex-col gap-4" onsubmit={save}>
		<TextField label={t('lists.name')} bind:value={form.name} required maxlength={200} />
		<TextField label={t('lists.description')} bind:value={form.description} />
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" type="submit" form="list-form" loading={busy} disabled={!form.name.trim()}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
