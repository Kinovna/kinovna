<script lang="ts">
	import AuthShell from '#lib/components/AuthShell.svelte';
	import { session } from '#lib/session.ts';
	import { deviceInfo, errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Spinner, TextField } from '@kinovna/ui';
	import { CircleCheck } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';

	const invite = page.url.searchParams.get('invite')?.trim() || null;

	let info = $state.raw<Schemas['RegistrationInfo'] | null>(null);
	let loadError = $state<string | null>(null);
	let username = $state('');
	let password = $state('');
	let confirmPassword = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);
	let pending = $state(false);

	/** Registration possible: a working invitation, or open registration. */
	let allowed = $derived(info !== null && (invite ? info.invite_valid === true : info.open));

	unwrap(session.client.GET('/api/v1/auth/registration', { params: { query: { invite: invite ?? undefined } } })).then(
		(value) => (info = value),
		(e: unknown) => (loadError = errorMessage(e))
	);

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		if (password !== confirmPassword) {
			error = t('auth.register.mismatch');
			return;
		}
		busy = true;
		error = null;
		try {
			const result = await session.register(username.trim(), password, invite, deviceInfo());
			if (result === 'pending') pending = true;
			else await goto('/', { replace: true });
		} catch (e) {
			error = errorMessage(e);
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>{t('auth.register.title')} · {session.serverName}</title></svelte:head>

<AuthShell title={t('auth.register.title')} subtitle={t('auth.register.subtitle', { server: session.serverName })}>
	{#if loadError}
		<p class="text-sm text-danger" role="alert">{loadError}</p>
	{:else if info === null}
		<div class="flex justify-center py-6 text-accent"><Spinner /></div>
	{:else if pending}
		<div class="flex flex-col items-center gap-3 text-center">
			<CircleCheck size={40} class="text-success" />
			<p class="text-sm text-text">{t('auth.register.pending')}</p>
			<Button variant="primary" href="/login">{t('auth.register.toLogin')}</Button>
		</div>
	{:else if !allowed}
		<div class="flex flex-col gap-4">
			<p class="text-sm text-muted">{t(invite ? 'auth.register.inviteInvalid' : 'auth.register.closed')}</p>
			<Button variant="primary" href="/login">{t('auth.register.toLogin')}</Button>
		</div>
	{:else}
		<form class="flex flex-col gap-4" onsubmit={submit}>
			{#if !invite && info.approval}<p class="text-sm text-muted">{t('auth.register.approvalHint')}</p>{/if}
			<TextField label={t('auth.username')} bind:value={username} autocomplete="username" required />
			<TextField label={t('auth.password')} type="password" bind:value={password} autocomplete="new-password" minlength={8} required />
			<TextField label={t('auth.register.confirm')} type="password" bind:value={confirmPassword} autocomplete="new-password" minlength={8} required />
			{#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
			<Button type="submit" variant="primary" size="lg" loading={busy}>{t('auth.register.submit')}</Button>
			<a href="/login" class="text-center text-sm text-muted hover:text-text">{t('auth.register.haveAccount')}</a>
		</form>
	{/if}
</AuthShell>
