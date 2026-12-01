<script lang="ts">
	import { ALL_PLUGINS, permissionDescription, permissionTitle, type RoleContent } from '#lib/roles.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Switch, TextField, toast } from '@kinovna/ui';
	import { SvelteSet } from 'svelte/reactivity';
	import RoleContentEditor from './RoleContentEditor.svelte';

	type Permission = Schemas['PermissionDto'];
	type Role = Schemas['RoleDto'];

	/** Creates a role (`role` empty) or edits its name, description and permissions. */
	let {
		role = null,
		catalog,
		open = $bindable(false),
		onsaved
	}: { role?: Role | null; catalog: Permission[]; open?: boolean; onsaved: () => void } = $props();

	// svelte-ignore state_referenced_locally
	let form = $state({ name: role?.name ?? '', description: role?.description ?? '' });
	// svelte-ignore state_referenced_locally
	let content = $state<RoleContent>({
		library_access: role?.library_access ? role.library_access.map((l) => ({ ...l })) : null,
		max_age: role?.max_age ?? null,
		allow_unrated: role?.allow_unrated ?? true
	});
	// svelte-ignore state_referenced_locally
	const selected = new SvelteSet<string>(role?.permissions ?? []);
	let busy = $state(false);

	const GROUPS = ['playback', 'library', 'administration'] as const;
	let core = $derived(GROUPS.map((g) => ({ group: g, items: catalog.filter((p) => p.group === g) })));
	/** Plugin permissions grouped by plugin. */
	let plugins = $derived.by(() => {
		const items = catalog.filter((p) => p.group === 'plugins');
		const ids = items.map((p) => p.plugin_id ?? '').filter((id, i, all) => all.indexOf(id) === i);
		return ids.map((id) => {
			const own = items.filter((p) => (p.plugin_id ?? '') === id);
			return { id, name: own[0]?.plugin_name ?? id, items: own };
		});
	});
	let allPlugins = $derived(selected.has(ALL_PLUGINS));

	function toggle(key: string, on: boolean) {
		if (on) selected.add(key);
		else selected.delete(key);
	}

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		const body = { name: form.name, description: form.description, permissions: [...selected] };
		const restrictions = { ...content, library_access: content.library_access?.filter((l) => l.root_id) ?? null };
		try {
			if (role) {
				await unwrap(
					session.client.PATCH('/api/v1/admin/roles/{key}', {
						params: { path: { key: role.key } },
						body: { ...body, content: restrictions }
					})
				);
			} else {
				await unwrap(session.client.POST('/api/v1/admin/roles', { body: { ...body, ...restrictions } }));
			}
			toast.success(t('common.saved'));
			open = false;
			onsaved();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

{#snippet permission(p: Permission, disabled = false)}
	<label class="flex cursor-pointer items-start gap-3 rounded-lg px-2 py-2 hover:bg-surface-2">
		<input
			type="checkbox"
			class="mt-0.5 size-4 accent-[var(--color-accent)]"
			checked={selected.has(p.key) || disabled}
			{disabled}
			onchange={(e) => toggle(p.key, e.currentTarget.checked)}
		/>
		<span class="flex flex-col">
			<span class="text-sm text-text">{permissionTitle(p)}</span>
			{#if permissionDescription(p)}<span class="text-xs text-muted">{permissionDescription(p)}</span>{/if}
		</span>
	</label>
{/snippet}

<Dialog bind:open title={role ? t('roles.edit') : t('roles.add')} size="lg">
	<form id="role-form" class="flex flex-col gap-5" onsubmit={save}>
		<div class="grid gap-4 sm:grid-cols-2">
			<TextField label={t('roles.name')} bind:value={form.name} required maxlength={128} />
			<TextField label={t('roles.description')} bind:value={form.description} />
		</div>
		<section>
			<h3 class="mb-2 text-xs font-semibold tracking-wider text-faint uppercase">{t('roles.group.content')}</h3>
			<RoleContentEditor bind:content />
		</section>
		{#each core as section (section.group)}
			<section>
				<h3 class="mb-1 text-xs font-semibold tracking-wider text-faint uppercase">{t(`roles.group.${section.group}`)}</h3>
				{#each section.items as p (p.key)}{@render permission(p)}{/each}
			</section>
		{/each}
		<section>
			<h3 class="mb-1 text-xs font-semibold tracking-wider text-faint uppercase">{t('roles.group.plugins')}</h3>
			<div class="px-2 py-2">
				<Switch
					label={t('roles.allPlugins')}
					hint={t('roles.allPluginsHint')}
					bind:checked={() => allPlugins, (v) => toggle(ALL_PLUGINS, v)}
				/>
			</div>
			{#each plugins as plugin (plugin.id)}
				<p class="mt-2 px-2 text-sm font-semibold text-text">{plugin.name}</p>
				{#each plugin.items as p (p.key)}{@render permission(p, allPlugins && p.key.endsWith('.use'))}{/each}
			{:else}
				<p class="px-2 text-sm text-muted">{t('roles.noPlugins')}</p>
			{/each}
		</section>
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" type="submit" form="role-form" loading={busy} disabled={!form.name.trim()}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
