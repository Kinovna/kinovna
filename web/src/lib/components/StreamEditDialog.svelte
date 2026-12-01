<script lang="ts">
	import { languageOptions } from '#lib/languages.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, SelectField, Switch, TextField, toast } from '@kinovna/ui';

	type Stream = Schemas['StreamDto'];

	/** Manual track edit; stored as override so re-analysis keeps it. */
	let {
		stream,
		open = $bindable(false),
		onsaved
	}: { stream: Stream; open?: boolean; onsaved: (version: Schemas['VersionDto']) => void } = $props();

	// svelte-ignore state_referenced_locally
	let form = $state({
		language: stream.language ?? '',
		title: stream.title ?? '',
		is_forced: stream.is_forced,
		is_sdh: stream.is_sdh,
		is_default: stream.is_default
	});
	let busy = $state(false);

	async function save() {
		busy = true;
		try {
			const version = await unwrap(
				session.client.PATCH('/api/v1/admin/streams/{id}', {
					params: { path: { id: stream.id } },
					body: {
						language: form.language || null,
						title: form.title.trim() || null,
						is_forced: form.is_forced,
						is_sdh: form.is_sdh,
						is_default: form.is_default
					}
				})
			);
			toast.success(t('common.saved'));
			open = false;
			onsaved(version);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

<Dialog bind:open title={t('item.file.editStream')} size="sm">
	<div class="flex flex-col gap-4">
		<SelectField
			label={t('item.file.language')}
			options={[{ value: '', label: t('common.unknown') }, ...languageOptions()]}
			bind:value={form.language}
		/>
		<TextField label={t('item.file.title')} bind:value={form.title} />
		<Switch label={t('item.default')} bind:checked={form.is_default} />
		{#if stream.kind === 'subtitle'}
			<Switch label={t('item.forced')} bind:checked={form.is_forced} />
			<Switch label={t('item.sdh')} bind:checked={form.is_sdh} />
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" loading={busy} onclick={save}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
