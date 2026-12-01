<script lang="ts">
	import { ApiError, errorMessage, t, type Schemas } from '@kinovna/core';
	import { Button, Card, SchemaForm, toast } from '@kinovna/ui';
	import { CircleCheck, CircleX } from '@lucide/svelte';
	import type { Snippet } from 'svelte';

	type Group = Schemas['SettingsGroup'];
	type Values = Record<string, unknown>;

	/**
	 * A settings group rendered from its JSON schema: form, optional check and save. Used for
	 * server settings and for per-user settings of extensions (connected services).
	 */
	let {
		group,
		onsave,
		ontest,
		badges,
		actions,
		plain = false
	}: {
		group: Group;
		/** Saves the changed values (only changed ones; an empty secret means "keep"). */
		onsave: (changes: Values) => Promise<void>;
		/** Checks the group with unsaved changes. */
		ontest?: (changes: Values) => Promise<Schemas['CheckReport']>;
		/** Next to the title. */
		badges?: Snippet;
		/** Extra buttons before "Check" and "Save". */
		actions?: Snippet;
		/** Without the card frame and title (inside a dialog). */
		plain?: boolean;
	} = $props();

	/** Editable copy; resets whenever the server sends the group again. */
	let draft = $derived.by(() => {
		const values = $state<Values>({ ...group.values });
		return values;
	});
	let errors = $state<Record<string, string>>({});
	let saving = $state(false);
	let testing = $state(false);
	let report = $state.raw<Schemas['CheckReport'] | null>(null);

	function changes(): Values {
		const out: Values = {};
		for (const [key, value] of Object.entries(draft)) {
			const secret = key in group.secrets;
			if (secret ? value !== '' && value != null : JSON.stringify(value) !== JSON.stringify(group.values[key])) {
				out[key] = value;
			}
		}
		return out;
	}

	async function save() {
		saving = true;
		errors = {};
		try {
			await onsave(changes());
			toast.success(t('common.saved'));
		} catch (e) {
			if (e instanceof ApiError && e.errors.length > 0) errors = Object.fromEntries(e.errors.map((f) => [f.field, f.message]));
			toast.error(errorMessage(e));
		} finally {
			saving = false;
		}
	}

	async function test() {
		if (!ontest) return;
		testing = true;
		try {
			report = await ontest(changes());
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			testing = false;
		}
	}
</script>

{#snippet content()}
	<SchemaForm schema={group.schema as never} bind:values={draft} secrets={group.secrets} {errors} />
	{#if report}
		<ul class="mt-5 flex flex-col gap-1.5 rounded-xl bg-surface-2 p-3">
			{#each report.items as item (item.name)}
				<li class={['flex items-start gap-2 text-sm', item.ok ? 'text-success' : 'text-danger']}>
					{#if item.ok}<CircleCheck size={16} class="mt-0.5 shrink-0" />{:else}<CircleX size={16} class="mt-0.5 shrink-0" />{/if}
					<span><span class="font-medium">{item.name}</span> · <span class="text-muted">{item.message}</span></span>
				</li>
			{/each}
		</ul>
	{/if}
	<div class="mt-6 flex flex-wrap justify-end gap-2">
		{@render actions?.()}
		{#if group.testable && ontest}
			<Button loading={testing} onclick={test}>{t('settings.test')}</Button>
		{/if}
		<Button variant="primary" loading={saving} onclick={save}>{t('settings.saveGroup')}</Button>
	</div>
{/snippet}

{#if plain}
	{@render content()}
{:else}
	<Card title={group.title} description={group.description} actions={badges}>
		{@render content()}
	</Card>
{/if}
