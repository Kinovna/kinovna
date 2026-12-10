<script lang="ts">
	import { copyText } from '#lib/clipboard.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, formatDate, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Card, Dialog, SelectField, Spinner, TextField, confirm, toast } from '@kinovna/ui';
	import { Copy, Link2, Plus, Trash2 } from '@lucide/svelte';

	type Invite = Schemas['InviteDto'];

	/** Invitation links for registration: list, copying the link, new link and cancelling. */
	let { roles }: { roles: { value: string; label: string }[] } = $props();

	let invites = $state.raw<Invite[] | null>(null);
	let open = $state(false);
	let busy = $state(false);
	const EMPTY = { role: 'user', note: '', maxUses: '1', validDays: '7', accessDays: '' };
	let form = $state({ ...EMPTY });

	async function load() {
		try {
			invites = await unwrap(session.client.GET('/api/v1/admin/invites'));
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	load();

	function link(invite: Invite) {
		return `${location.origin}/register?invite=${encodeURIComponent(invite.code)}`;
	}

	async function copy(invite: Invite) {
		try {
			await copyText(link(invite));
			toast.success(t('common.copied'));
		} catch {
			toast.error(t('errors.unknown'));
		}
	}

	/** Empty field = no limit (a number input may hand over a number or nothing). */
	function limit(value: unknown): number | null {
		const n = Number(value);
		return value !== '' && value != null && Number.isInteger(n) && n > 0 ? n : null;
	}

	async function create(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		try {
			const invite = await unwrap(
				session.client.POST('/api/v1/admin/invites', {
					body: {
						role: form.role,
						note: form.note.trim() || null,
						max_uses: limit(form.maxUses),
						valid_days: limit(form.validDays),
						access_days: limit(form.accessDays)
					}
				})
			);
			open = false;
			form = { ...EMPTY };
			await load();
			await copy(invite);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}

	async function remove(invite: Invite) {
		const ok = await confirm({ title: t('users.invites.delete'), message: t('users.invites.deleteConfirm'), confirmLabel: t('common.delete'), danger: true });
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/admin/invites/{id}', { params: { path: { id: invite.id } } }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	function roleName(key: string) {
		return roles.find((r) => r.value === key)?.label ?? key;
	}

	/** Uses, expiry and access of new accounts in one line. */
	function details(invite: Invite) {
		return [
			invite.max_uses == null ? t('users.invites.usesUnlimited', { uses: invite.uses }) : t('users.invites.uses', { uses: invite.uses, max: invite.max_uses }),
			invite.expires_at ? t('users.invites.expires', { date: formatDate(invite.expires_at) }) : t('users.invites.noExpiry'),
			invite.access_days ? t('users.invites.access', { days: invite.access_days }) : null
		]
			.filter(Boolean)
			.join(' · ');
	}
</script>

<Card>
	<div class="mb-3 flex flex-wrap items-center gap-3">
		<div class="min-w-0 flex-1">
			<h2 class="flex items-center gap-2 font-semibold text-text"><Link2 size={18} />{t('users.invites.title')}</h2>
			<p class="text-sm text-muted">{t('users.invites.hint')}</p>
		</div>
		<Button size="sm" variant="secondary" onclick={() => (open = true)}>
			{#snippet icon()}<Plus size={16} />{/snippet}
			{t('users.invites.create')}
		</Button>
	</div>
	{#if invites === null}
		<div class="flex justify-center py-4 text-accent"><Spinner /></div>
	{:else if invites.length === 0}
		<p class="py-2 text-sm text-faint">{t('users.invites.empty')}</p>
	{:else}
		<ul class="flex flex-col divide-y divide-line">
			{#each invites as invite (invite.id)}
				<li class={['flex flex-wrap items-center gap-3 py-2.5', { 'opacity-50': !invite.usable }]}>
					<div class="min-w-0 flex-1">
						<p class="flex flex-wrap items-center gap-2 text-sm font-medium text-text">
							{invite.note ?? t('users.invites.untitled')}
							<Badge tone="info">{roleName(invite.role)}</Badge>
							{#if !invite.usable}<Badge tone="danger">{t('users.invites.expired')}</Badge>{/if}
						</p>
						<p class="text-xs text-muted">{details(invite)}</p>
					</div>
					{#if invite.usable}
						<Button size="sm" variant="ghost" onclick={() => copy(invite)}>
							{#snippet icon()}<Copy size={16} />{/snippet}
							{t('users.invites.copy')}
						</Button>
					{/if}
					<Button size="sm" variant="ghost" aria-label={t('users.invites.delete')} onclick={() => remove(invite)}>
						{#snippet icon()}<Trash2 size={16} />{/snippet}
					</Button>
				</li>
			{/each}
		</ul>
	{/if}
</Card>

<Dialog bind:open title={t('users.invites.create')} size="sm">
	<form id="create-invite" class="flex flex-col gap-4" onsubmit={create}>
		<TextField label={t('users.invites.note')} hint={t('users.invites.noteHint')} bind:value={form.note} maxlength={200} autocomplete="off" />
		<SelectField label={t('users.role')} options={roles} bind:value={form.role} />
		<div class="grid grid-cols-3 gap-3">
			<TextField label={t('users.invites.maxUses')} type="number" min={1} max={10000} bind:value={form.maxUses} />
			<TextField label={t('users.invites.validDays')} type="number" min={1} max={3650} bind:value={form.validDays} />
			<TextField label={t('users.invites.accessDays')} type="number" min={1} max={3650} bind:value={form.accessDays} />
		</div>
		<p class="text-xs text-faint">{t('users.invites.limitsHint')}</p>
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form="create-invite" variant="primary" loading={busy}>{t('users.invites.createCopy')}</Button>
	{/snippet}
</Dialog>
