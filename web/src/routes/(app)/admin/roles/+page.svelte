<script lang="ts">
	import RoleEditDialog from '#lib/components/RoleEditDialog.svelte';
	import { isRestricted, roleLabel } from '#lib/roles.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, PageHeader, Spinner, confirm, toast } from '@kinovna/ui';
	import { Pencil, Plus, ShieldCheck, Trash2 } from '@lucide/svelte';

	type Role = Schemas['RoleDto'];

	let roles = $state.raw<Role[] | null>(null);
	let catalog = $state.raw<Schemas['PermissionDto'][]>([]);
	/** Role being edited; `null` with `editOpen` = new role. */
	let editing = $state<Role | null>(null);
	let editOpen = $state(false);

	async function load() {
		try {
			[roles, catalog] = await Promise.all([
				unwrap(session.client.GET('/api/v1/admin/roles')),
				unwrap(session.client.GET('/api/v1/admin/permissions'))
			]);
		} catch (e) {
			roles = [];
			toast.error(errorMessage(e));
		}
	}
	load();

	/** Role changes apply immediately; the signed-in user may have been affected too. */
	async function saved() {
		await Promise.all([load(), session.refresh()]);
	}

	function edit(role: Role | null) {
		editing = role;
		editOpen = true;
	}

	async function remove(role: Role) {
		const ok = await confirm({
			title: t('roles.delete'),
			message: t('roles.deleteConfirm', { name: roleLabel(role) }),
			confirmLabel: t('common.delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/admin/roles/{key}', { params: { path: { key: role.key } } }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	function summary(role: Role) {
		if (role.permissions.includes('*')) return t('roles.everything');
		return t('roles.permissionCount', { count: role.permissions.length });
	}
</script>

<svelte:head><title>{t('roles.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('roles.title')} description={t('roles.intro')}>
	{#snippet actions()}
		<Button variant="primary" onclick={() => edit(null)}>
			{#snippet icon()}<Plus size={18} />{/snippet}
			{t('roles.add')}
		</Button>
	{/snippet}
</PageHeader>

{#if roles === null}
	<div class="flex justify-center py-16 text-accent"><Spinner size={28} /></div>
{:else}
	<div class="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
		{#each roles as role (role.key)}
			{@const admin = role.permissions.includes('*')}
			<div class="flex flex-col gap-3 rounded-2xl border border-line bg-surface p-4">
				<div class="flex items-start gap-3">
					<div class="flex size-10 shrink-0 items-center justify-center rounded-xl bg-surface-2 text-accent"><ShieldCheck size={20} /></div>
					<div class="min-w-0 flex-1">
						<p class="truncate font-semibold text-text">{roleLabel(role)}</p>
						<p class="text-sm text-muted">{role.description || summary(role)}</p>
					</div>
				</div>
				<div class="flex flex-wrap gap-1">
					{#if role.builtin}<Badge>{t('roles.builtinBadge')}</Badge>{/if}
					<Badge tone={admin ? 'accent' : 'info'}>{summary(role)}</Badge>
					{#if isRestricted(role)}<Badge tone="danger">{t('roles.content.restrictedBadge')}</Badge>{/if}
					<Badge>{t('roles.userCount', { count: role.user_count })}</Badge>
				</div>
				{#if !admin}
					<div class="mt-auto flex gap-2">
						<Button size="sm" variant="ghost" onclick={() => edit(role)}>
							{#snippet icon()}<Pencil size={16} />{/snippet}
							{t('roles.edit')}
						</Button>
						{#if !role.builtin}
							<Button size="sm" variant="ghost" onclick={() => remove(role)} disabled={role.user_count > 0} title={role.user_count > 0 ? t('roles.inUse') : undefined}>
								{#snippet icon()}<Trash2 size={16} />{/snippet}
								{t('roles.delete')}
							</Button>
						{/if}
					</div>
				{/if}
			</div>
		{/each}
	</div>
{/if}

{#if editOpen}
	<RoleEditDialog role={editing} {catalog} bind:open={editOpen} onsaved={saved} />
{/if}
