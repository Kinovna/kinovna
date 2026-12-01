<script lang="ts">
	import AuthShell from '#lib/components/AuthShell.svelte';
	import FolderPicker from '#lib/components/FolderPicker.svelte';
	import { session } from '#lib/session.ts';
	import { ApiError, deviceInfo, errorMessage, i18n, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, SelectField, TextField, toast } from '@kinovna/ui';
	import { CircleCheck, CircleX } from '@lucide/svelte';
	import { goto } from '$app/navigation';

	const TOTAL = 4;
	const LANGUAGES = ['cs-CZ', 'en-US', 'sk-SK', 'de-DE'];

	let step = $state(1);
	let busy = $state(false);
	let error = $state<string | null>(null);
	let fieldErrors = $state<Record<string, string>>({});

	let username = $state('');
	let password = $state('');
	let password2 = $state('');
	let serverName = $state(session.serverName);
	let publicUrl = $state(globalThis.location?.origin ?? '');
	let tmdbToken = $state('');
	let language = $state('en-US');
	let tokenCheck = $state<{ ok: boolean; message: string } | null>(null);

	let rootName = $state('');
	let rootPath = $state('');
	let tokens = $state.raw<Schemas['TokenResponse'] | null>(null);

	const names = new Intl.DisplayNames([i18n.locale], { type: 'language' });
	let languageOptions = $derived(LANGUAGES.map((l) => ({ value: l, label: names.of(l) ?? l })));

	function next(event: SubmitEvent) {
		event.preventDefault();
		error = null;
		if (step === 1 && password !== password2) {
			fieldErrors = { password2: t('setup.admin.mismatch') };
			return;
		}
		fieldErrors = {};
		if (step === 3) submit();
		else step++;
	}

	async function verifyToken() {
		busy = true;
		tokenCheck = null;
		try {
			const report = await unwrap(
				session.client.POST('/api/v1/setup/test/{group}', {
					params: { path: { group: 'metadata' } },
					body: { values: { 'tmdb.token': tmdbToken.trim() } }
				})
			);
			const item = report.items.find((i) => i.name === 'tmdb') ?? report.items[0];
			tokenCheck = { ok: report.ok, message: report.ok ? t('setup.metadata.valid') : (item?.message ?? t('errors.unknown')) };
		} catch (e) {
			tokenCheck = { ok: false, message: errorMessage(e) };
		} finally {
			busy = false;
		}
	}

	/** Creates the admin and settings; the storage step then runs as the new admin. */
	async function submit() {
		busy = true;
		try {
			tokens = await unwrap(
				session.client.POST('/api/v1/setup', {
					body: {
						admin: { username: username.trim(), password },
						device: deviceInfo(),
						server_name: serverName.trim(),
						public_url: publicUrl.trim() || null,
						tmdb_token: tmdbToken.trim() || null,
						metadata_language: language
					}
				})
			);
			// tokens only for API calls; the session is accepted after the last step
			session.api.store.set({ access_token: tokens.access_token, refresh_token: tokens.refresh_token, device_id: tokens.device_id });
			step = 4;
		} catch (e) {
			error = errorMessage(e);
			if (e instanceof ApiError) {
				fieldErrors = Object.fromEntries(e.errors.map((f) => [f.field, f.message]));
				if (fieldErrors.username || fieldErrors.password) step = 1;
			}
		} finally {
			busy = false;
		}
	}

	async function finish(withRoot: boolean) {
		busy = true;
		error = null;
		try {
			if (withRoot && rootPath) {
				await unwrap(session.client.POST('/api/v1/admin/roots', { body: { name: rootName.trim() || rootPath, path: rootPath } }));
			}
			if (tokens) session.accept(tokens);
			toast.success(t('setup.done'));
			await goto('/', { replace: true });
		} catch (e) {
			error = errorMessage(e);
		} finally {
			busy = false;
		}
	}

	let titles = $derived([t('setup.admin.title'), t('setup.server.title'), t('setup.metadata.title'), t('setup.storage.title')]);
	let descriptions = $derived([
		t('setup.admin.description'),
		t('setup.server.description'),
		t('setup.metadata.description'),
		t('setup.storage.description')
	]);
</script>

<svelte:head><title>{t('setup.title')}</title></svelte:head>

<AuthShell title={titles[step - 1]} subtitle={descriptions[step - 1]} wide>
	<div class="mb-6 flex items-center gap-2">
		{#each { length: TOTAL } as _, i (i)}
			<div class={['h-1 flex-1 rounded-full', i < step ? 'bg-accent' : 'bg-surface-3']}></div>
		{/each}
	</div>
	<p class="mb-4 text-xs font-medium tracking-wider text-faint uppercase">
		{t('setup.step', { current: step, total: TOTAL })}
	</p>

	{#if step < 4}
		<form class="flex flex-col gap-4" onsubmit={next}>
			{#if step === 1}
				<TextField label={t('auth.username')} bind:value={username} error={fieldErrors.username} autocomplete="username" required />
				<TextField
					label={t('auth.password')}
					type="password"
					hint={t('setup.admin.passwordHint')}
					error={fieldErrors.password}
					bind:value={password}
					autocomplete="new-password"
					minlength={8}
					required
				/>
				<TextField
					label={t('setup.admin.passwordAgain')}
					type="password"
					error={fieldErrors.password2}
					bind:value={password2}
					autocomplete="new-password"
					required
				/>
			{:else if step === 2}
				<TextField label={t('setup.server.name')} bind:value={serverName} error={fieldErrors['general.server_name']} required />
				<TextField
					label={t('setup.server.publicUrl')}
					type="url"
					hint={t('setup.server.publicUrlHint')}
					error={fieldErrors['general.public_url']}
					bind:value={publicUrl}
				/>
			{:else}
				<TextField
					label={t('setup.metadata.token')}
					type="password"
					hint={t('setup.metadata.tokenHint')}
					bind:value={tmdbToken}
					autocomplete="off"
				/>
				<div class="flex items-center gap-3">
					<Button size="sm" disabled={!tmdbToken.trim()} loading={busy && !tokens} onclick={verifyToken}>
						{t('setup.metadata.verify')}
					</Button>
					{#if tokenCheck}
						<span class={['flex items-center gap-1.5 text-sm', tokenCheck.ok ? 'text-success' : 'text-danger']}>
							{#if tokenCheck.ok}<CircleCheck size={16} />{:else}<CircleX size={16} />{/if}
							{tokenCheck.message}
						</span>
					{/if}
				</div>
				<SelectField label={t('setup.metadata.language')} options={languageOptions} bind:value={language} />
				{#if !tmdbToken.trim()}<p class="text-sm text-muted">{t('setup.metadata.skipHint')}</p>{/if}
			{/if}

			{#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
			<div class="mt-2 flex justify-between">
				<Button variant="ghost" disabled={step === 1 || busy} onclick={() => step--}>{t('common.back')}</Button>
				<Button type="submit" variant="primary" loading={busy && step === 3}>
					{step === 3 ? t('setup.finish') : t('common.next')}
				</Button>
			</div>
		</form>
	{:else}
		<div class="flex flex-col gap-4">
			{#if rootPath}
				<TextField label={t('setup.storage.name')} bind:value={rootName} />
				<TextField label={t('setup.storage.path')} value={rootPath} readonly />
				<Button size="sm" variant="ghost" onclick={() => (rootPath = '')}>{t('storage.browse')}</Button>
			{:else}
				<FolderPicker
					onpick={(path, name) => {
						rootPath = path;
						rootName ||= name;
					}}
				/>
			{/if}
			{#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
			<div class="mt-2 flex justify-between">
				<Button variant="ghost" disabled={busy} onclick={() => finish(false)}>{t('common.skip')}</Button>
				<Button variant="primary" disabled={!rootPath} loading={busy} onclick={() => finish(true)}>{t('common.save')}</Button>
			</div>
		</div>
	{/if}
</AuthShell>
