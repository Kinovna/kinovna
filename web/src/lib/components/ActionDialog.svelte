<script lang="ts">
	import { t, type Schemas } from '@kinovna/core';
	import { Button, Dialog, SchemaForm } from '@kinovna/ui';
	import { untrack } from 'svelte';

	/** Form of an extension action (`input_schema`); the values go to the action as its input. */
	let {
		action,
		busy,
		onsubmit,
		onclose
	}: {
		action: Schemas['ItemActionDto'];
		busy: boolean;
		onsubmit: (values: Record<string, unknown>) => void;
		onclose: () => void;
	} = $props();

	type Schema = { properties?: Record<string, { default?: unknown }> };
	let schema = $derived((action.input_schema ?? {}) as Schema);

	// defaults from the schema; the dialog is created for one action (the parent recreates it when it changes)
	let values = $state<Record<string, unknown>>(
		untrack(() =>
			Object.fromEntries(
				Object.entries(schema.properties ?? {})
					.filter(([, p]) => p.default !== undefined)
					.map(([key, p]) => [key, p.default])
			)
		)
	);
</script>

<Dialog open title={action.label} size="md" {onclose}>
	<form
		id="action-form"
		onsubmit={(e) => {
			e.preventDefault();
			onsubmit(values);
		}}
	>
		<SchemaForm schema={schema as never} bind:values disabled={busy} />
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={onclose}>{t('common.cancel')}</Button>
		<Button variant="primary" type="submit" form="action-form" loading={busy}>{t('item.actionSubmit')}</Button>
	{/snippet}
</Dialog>
