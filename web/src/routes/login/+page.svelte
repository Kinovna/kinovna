<script lang="ts">
	import AuthShell from '#lib/components/AuthShell.svelte';
	import ChangeServerButton from '#lib/components/ChangeServerButton.svelte';
	import { safeNext } from '#lib/navigation.ts';
	import { session } from '#lib/session.ts';
	import { deviceInfo, errorMessage, loadProfiles, t, unwrap } from '@kinovna/core';
	import { Button, TextField } from '@kinovna/ui';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';

	let username = $state('');
	let password = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);
	/** Open registration: the form offers a link to create an account. */
	let canRegister = $state(false);

	unwrap(session.client.GET('/api/v1/auth/registration')).then(
		(info) => (canRegister = info.open),
		() => {}
	);

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		error = null;
		try {
			await session.login(username.trim(), password, deviceInfo());
			// return to the page before sign-in, only within Kinovna; an account with profiles picks a profile first
			const next = safeNext(page.url.searchParams.get('next'));
			const profiles = await loadProfiles(session.client).catch(() => null);
			const target = profiles && profiles.profiles.length > 1 ? `/profiles?next=${encodeURIComponent(next)}` : next;
			await goto(target, { replace: true });
		} catch (e) {
			error = errorMessage(e);
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>{t('auth.title')} · {session.serverName}</title></svelte:head>

<AuthShell title={t('auth.title')} subtitle={t('auth.subtitle', { server: session.serverName })}>
	<form class="flex flex-col gap-4" onsubmit={submit}>
		<TextField label={t('auth.username')} bind:value={username} autocomplete="username" required />
		<TextField label={t('auth.password')} type="password" bind:value={password} autocomplete="current-password" required />
		{#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
		<Button type="submit" variant="primary" size="lg" loading={busy}>{t('auth.submit')}</Button>
		{#if canRegister}
			<a href="/register" class="text-center text-sm text-muted hover:text-text">{t('auth.register.link')}</a>
		{/if}
		<ChangeServerButton />
	</form>
</AuthShell>
