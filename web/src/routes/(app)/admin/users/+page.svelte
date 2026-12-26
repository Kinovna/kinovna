<script lang="ts">
	import InvitesCard from '#lib/components/InvitesCard.svelte';
	import UserAccessDialog from '#lib/components/UserAccessDialog.svelte';
	import UserLimitsDialog from '#lib/components/UserLimitsDialog.svelte';
	import { roleLabel } from '#lib/roles.ts';
	import { session } from '#lib/session.ts';
	import { deviceInfo, errorMessage, formatDate, formatDateTime, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Card, Dialog, PageHeader, SelectField, Spinner, TextField, confirm, toast } from '@kinovna/ui';
	import { CalendarClock, Check, Gauge, KeyRound, LogIn, Plus, Trash2, UserRound, X } from '@lucide/svelte';

	type User = Schemas['UserDto'];

	let users = $state.raw<User[] | null>(null);
	let roleList = $state.raw<Schemas['RoleDto'][]>([]);

	let addOpen = $state(false);
	let form = $state({ username: '', password: '', role: 'user' });
	let passwordFor = $state<User | null>(null);
	let passwordOpen = $state(false);
	let newPassword = $state('');
	let accessFor = $state<User | null>(null);
	let accessOpen = $state(false);
	let limitFor = $state<User | null>(null);
	let limitOpen = $state(false);
	let busy = $state(false);

	async function load() {
		try {
			[users, roleList] = await Promise.all([
				unwrap(session.client.GET('/api/v1/admin/users')),
				unwrap(session.client.GET('/api/v1/admin/roles'))
			]);
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	load();

	async function add(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		try {
			await unwrap(session.client.POST('/api/v1/admin/users', { body: { ...form, username: form.username.trim() } }));
			addOpen = false;
			form = { username: '', password: '', role: 'user' };
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}

	async function update(user: User, body: Schemas['UpdateUser']) {
		try {
			await unwrap(session.client.PATCH('/api/v1/admin/users/{id}', { params: { path: { id: user.id } }, body }));
			await load();
			return true;
		} catch (e) {
			toast.error(errorMessage(e));
			return false;
		}
	}

	async function setPassword(event: SubmitEvent) {
		event.preventDefault();
		if (!passwordFor) return;
		busy = true;
		if (await update(passwordFor, { password: newPassword })) {
			toast.success(t('common.saved'));
			passwordOpen = false;
		}
		busy = false;
	}

	async function setAccess(until: string | null) {
		if (!accessFor || !(await update(accessFor, { access_until: until }))) return false;
		toast.success(t('common.saved'));
		return true;
	}

	async function setLimits(limits: Schemas['UpdateUser']) {
		if (!limitFor || !(await update(limitFor, limits))) return false;
		toast.success(t('common.saved'));
		return true;
	}

	/** Access expired (without grace, which the server handles). */
	function accessExpired(user: User): boolean {
		return !!user.access_until && new Date(user.access_until).getTime() <= Date.now();
	}

	async function approve(user: User) {
		if (await update(user, { disabled: false })) toast.success(t('users.approved', { name: user.username }));
	}

	async function remove(user: User) {
		const ok = await confirm(
			user.approval_pending
				? { title: t('users.reject'), message: t('users.rejectConfirm', { name: user.username }), confirmLabel: t('users.reject'), danger: true }
				: { title: t('common.delete'), message: t('users.deleteConfirm', { name: user.username }), confirmLabel: t('common.delete'), danger: true }
		);
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/admin/users/{id}', { params: { path: { id: user.id } } }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	async function impersonate(user: User) {
		const ok = await confirm({
			title: t('users.impersonate'),
			message: t('users.impersonateConfirm', { name: user.username }),
			confirmLabel: t('users.impersonate')
		});
		if (!ok) return;
		try {
			await session.impersonate(user.id, deviceInfo());
			// the whole app reloaded under the user (menu, plugins, caches)
			location.assign('/');
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	let roles = $derived(roleList.map((r) => ({ value: r.key, label: roleLabel(r) })));
</script>

<svelte:head><title>{t('users.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('users.title')}>
	{#snippet actions()}
		<Button variant="primary" onclick={() => (addOpen = true)}>
			{#snippet icon()}<Plus size={18} />{/snippet}
			{t('users.add')}
		</Button>
	{/snippet}
</PageHeader>

<Card>
	{#if users === null}
		<div class="flex justify-center py-8 text-accent"><Spinner /></div>
	{:else}
		<ul class="flex flex-col divide-y divide-line">
			{#each users as user (user.id)}
				{@const me = user.id === session.user?.id}
				<li class={['flex flex-wrap items-center gap-4 py-3', { 'opacity-50': user.disabled && !user.approval_pending }]}>
					<div class="rounded-full bg-surface-2 p-2.5 text-muted"><UserRound size={20} /></div>
					<div class="min-w-0 flex-1">
						<p class="flex items-center gap-2 font-medium text-text">
							{user.username}
							{#if me}<Badge tone="success">{t('users.you')}</Badge>{/if}
							{#if user.approval_pending}<Badge tone="accent">{t('users.pending')}</Badge>
							{:else if user.disabled}<Badge tone="danger">{t('users.disabled')}</Badge>{/if}
							{#if user.access_until}
								<Badge tone={accessExpired(user) ? 'danger' : 'info'}>
									{t(accessExpired(user) ? 'users.accessExpired' : 'users.accessUntil', { date: formatDate(user.access_until) })}
								</Badge>
							{/if}
							{#if user.max_streams != null}
								<Badge>{user.max_streams === 0 ? t('users.streamsNoneBadge') : t('users.streamsBadge', { count: user.max_streams })}</Badge>
							{/if}
							{#if user.list_rate_limit != null}
								<Badge>{user.list_rate_limit === 0 ? t('users.limitNoneBadge') : t('users.limitBadge', { count: user.list_rate_limit })}</Badge>
							{/if}
						</p>
						<p class="text-sm text-muted">{formatDateTime(user.created_at)}</p>
					</div>
					{#if user.approval_pending}
						<Button size="sm" variant="primary" onclick={() => approve(user)}>
							{#snippet icon()}<Check size={16} />{/snippet}
							{t('users.approve')}
						</Button>
						<Button size="sm" variant="ghost" onclick={() => remove(user)}>
							{#snippet icon()}<X size={16} />{/snippet}
							{t('users.reject')}
						</Button>
					{/if}
					<div class="w-40">
						<SelectField
							aria-label={t('users.role')}
							options={roles}
							disabled={me}
							value={user.role}
							onchange={(e) => update(user, { role: e.currentTarget.value })}
						/>
					</div>
					<Button
						size="sm"
						variant="ghost"
						onclick={() => {
							passwordFor = user;
							newPassword = '';
							passwordOpen = true;
						}}
					>
						{#snippet icon()}<KeyRound size={16} />{/snippet}
						{t('users.resetPassword')}
					</Button>
					<Button
						size="sm"
						variant="ghost"
						onclick={() => {
							accessFor = user;
							accessOpen = true;
						}}
					>
						{#snippet icon()}<CalendarClock size={16} />{/snippet}
						{t('users.access')}
					</Button>
					<Button
						size="sm"
						variant="ghost"
						onclick={() => {
							limitFor = user;
							limitOpen = true;
						}}
					>
						{#snippet icon()}<Gauge size={16} />{/snippet}
						{t('users.limit')}
					</Button>
					{#if !me && user.role !== 'admin' && !user.disabled}
						<Button size="sm" variant="ghost" onclick={() => impersonate(user)}>
							{#snippet icon()}<LogIn size={16} />{/snippet}
							{t('users.impersonate')}
						</Button>
					{/if}
					{#if !me && !user.approval_pending}
						<Button size="sm" variant="ghost" onclick={() => update(user, { disabled: !user.disabled })}>
							{user.disabled ? t('users.enable') : t('users.disable')}
						</Button>
						<Button size="sm" variant="ghost" aria-label={t('common.delete')} onclick={() => remove(user)}>
							{#snippet icon()}<Trash2 size={16} />{/snippet}
						</Button>
					{/if}
				</li>
			{/each}
		</ul>
	{/if}
</Card>

<div class="mt-6"><InvitesCard {roles} /></div>

<Dialog bind:open={addOpen} title={t('users.add')} size="sm">
	<form id="add-user" class="flex flex-col gap-4" onsubmit={add}>
		<TextField label={t('users.username')} bind:value={form.username} required autocomplete="off" />
		<TextField label={t('users.password')} type="password" bind:value={form.password} required minlength={8} autocomplete="new-password" />
		<SelectField label={t('users.role')} options={roles} bind:value={form.role} />
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (addOpen = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form="add-user" variant="primary" loading={busy}>{t('common.add')}</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={passwordOpen} title="{t('users.resetPassword')} · {passwordFor?.username ?? ''}" size="sm">
	<form id="set-password" onsubmit={setPassword}>
		<TextField label={t('auth.newPassword')} type="password" bind:value={newPassword} required minlength={8} autocomplete="new-password" />
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (passwordOpen = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form="set-password" variant="primary" loading={busy}>{t('common.save')}</Button>
	{/snippet}
</Dialog>

<UserAccessDialog bind:open={accessOpen} user={accessFor} onsave={setAccess} />
<UserLimitsDialog bind:open={limitOpen} user={limitFor} onsave={setLimits} />
