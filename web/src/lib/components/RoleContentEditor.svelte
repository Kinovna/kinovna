<script lang="ts">
	import { ageOptions, type RoleContent } from '#lib/roles.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, SelectField, Switch, TextField, toast } from '@kinovna/ui';
	import { FolderOpen, Plus, X } from '@lucide/svelte';

	/** What a role may see: only chosen storage folders and an age limit. */
	let { content = $bindable() }: { content: RoleContent } = $props();

	let roots = $state.raw<Schemas['RootDto'][]>([]);

	let rootOptions = $derived(roots.map((r) => ({ value: r.id, label: r.name })));
	let ages = $derived(ageOptions(t('roles.content.noAgeLimit')));

	function init(_node: HTMLElement) {
		void (async () => {
			try {
				roots = await unwrap(session.client.GET('/api/v1/admin/roots'));
			} catch (e) {
				toast.error(errorMessage(e));
			}
		})();
	}

	function setRestricted(on: boolean) {
		content.library_access = on ? [{ root_id: roots[0]?.id ?? '', path: '' }] : null;
	}

	function add() {
		content.library_access = [...(content.library_access ?? []), { root_id: roots[0]?.id ?? '', path: '' }];
	}

	function remove(index: number) {
		content.library_access = (content.library_access ?? []).filter((_, i) => i !== index);
	}
</script>

<div class="flex flex-col gap-4" {@attach init}>
	<div class="px-2">
		<Switch
			label={t('roles.content.restrict')}
			hint={t('roles.content.restrictHint')}
			bind:checked={() => content.library_access !== null, setRestricted}
		/>
	</div>
	{#if content.library_access}
		<ul class="flex flex-col gap-2 px-2">
			{#each content.library_access as location, i (i)}
				<li class="flex items-end gap-2">
					<FolderOpen size={18} class="mb-2.5 shrink-0 text-faint" />
					<div class="w-44 shrink-0">
						<SelectField label={i === 0 ? t('roles.content.root') : undefined} options={rootOptions} bind:value={location.root_id} />
					</div>
					<div class="flex-1">
						<TextField
							label={i === 0 ? t('roles.content.folder') : undefined}
							placeholder={t('roles.content.wholeRoot')}
							bind:value={location.path}
						/>
					</div>
					<Button size="sm" variant="ghost" aria-label={t('common.delete')} onclick={() => remove(i)}>
						{#snippet icon()}<X size={16} />{/snippet}
					</Button>
				</li>
			{/each}
		</ul>
		<div class="px-2">
			<Button size="sm" variant="ghost" onclick={add} disabled={roots.length === 0}>
				{#snippet icon()}<Plus size={16} />{/snippet}
				{t('roles.content.addFolder')}
			</Button>
		</div>
	{/if}
	<div class="grid gap-4 px-2 sm:grid-cols-2">
		<SelectField
			label={t('roles.content.maxAge')}
			hint={t('roles.content.maxAgeHint')}
			options={ages}
			bind:value={() => (content.max_age === null ? '' : String(content.max_age)), (v) => (content.max_age = v === '' ? null : Number(v))}
		/>
		{#if content.max_age !== null}
			<div class="pt-6">
				<Switch label={t('roles.content.allowUnrated')} hint={t('roles.content.allowUnratedHint')} bind:checked={content.allow_unrated} />
			</div>
		{/if}
	</div>
</div>
