<script lang="ts">
	import DeviceList from '#lib/components/DeviceList.svelte';
	import HomeLayoutEditor from '#lib/components/HomeLayoutEditor.svelte';
	import ProfilesSettings from '#lib/components/ProfilesSettings.svelte';
	import SubtitlePreview from '#lib/components/SubtitlePreview.svelte';
	import SubtitleStyleSettings from '#lib/components/SubtitleStyleSettings.svelte';
	import TrackPreferencesForm from '#lib/components/TrackPreferencesForm.svelte';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, LANGUAGES, errorMessage, t, unwrap } from '@kinovna/core';
	import { Button, Card, PageHeader, SelectField, TextField, toast } from '@kinovna/ui';
	import { invalidateAll } from '$app/navigation';

	let languageOptions = $derived([
		{ value: '', label: t('profile.languageDefault', { language: t(`languages.${session.defaultLanguage}`) }) },
		...LANGUAGES.map((code) => ({ value: code, label: t(`languages.${code}`) }))
	]);

	async function changeLanguage(value: string) {
		try {
			await session.setLanguage(value || null);
			toast.success(t('profile.languageSaved'));
			// titles and descriptions come from the server in the new language
			await invalidateAll();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	let current = $state('');
	let next = $state('');
	let busy = $state(false);

	async function changePassword(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		try {
			await unwrap(session.client.PUT('/api/v1/me/password', { body: { current_password: current, new_password: next } }));
			toast.success(t('auth.passwordChanged'));
			current = '';
			next = '';
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>{t('nav.profile')} · {session.serverName}</title></svelte:head>

<PageHeader title={session.user?.display_name ?? t('nav.profile')} />
<div class="grid gap-6 lg:grid-cols-2">
	<Card title={t('profile.language')} description={t('profile.languageHint')}>
		<SelectField
			label={t('profile.language')}
			options={languageOptions}
			bind:value={() => session.user?.language ?? '', (v) => changeLanguage(v)}
		/>
	</Card>
	<Card title={t('tracks.title')} description={t('tracks.description')}><TrackPreferencesForm /></Card>
	<Card title={t('tracks.lookTitle')} description={t('tracks.lookDescription')}>
		<div class="flex flex-col gap-4">
			<SubtitlePreview />
			<SubtitleStyleSettings wide />
		</div>
	</Card>
	{#if session.can(PERMISSIONS.profilePassword)}
	<Card title={t('auth.changePassword')}>
		<form class="flex flex-col gap-4" onsubmit={changePassword}>
			<TextField label={t('auth.currentPassword')} type="password" bind:value={current} required autocomplete="current-password" />
			<TextField label={t('auth.newPassword')} type="password" bind:value={next} required minlength={8} autocomplete="new-password" />
			<div><Button type="submit" variant="primary" loading={busy}>{t('common.save')}</Button></div>
		</form>
	</Card>
	{/if}
	<Card title={t('homeLayout.title')} description={t('homeLayout.description')}><HomeLayoutEditor /></Card>

<div class="lg:col-span-2"><ProfilesSettings /></div>
<Card title={t('devices.title')} description={t('devices.description')}><DeviceList /></Card>
</div>
