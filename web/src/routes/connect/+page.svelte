<script lang="ts">
	import AuthShell from '#lib/components/AuthShell.svelte';
	import ChangeServerButton from '#lib/components/ChangeServerButton.svelte';
	import { t } from '@kinovna/core';
	import { checkServer, connectServer, desktopErrorMessage, displayServer, savedServer } from '@kinovna/desktop';
	import { Button, Spinner, TextField } from '@kinovna/ui';
	import { page } from '$app/state';
	import { onMount } from 'svelte';

	/** Desktop app only: choose the Kinovna server; the window then loads the server's UI. */
	let address = $state('');
	let busy = $state(false);
	let error = $state<string | null>(null);
	/** Saved server opened automatically on start (`?change` shows the form instead). */
	let opening = $state<string | null>(null);

	async function connect(url: string) {
		busy = true;
		error = null;
		try {
			const server = await checkServer(url);
			// the window navigates to the server, this page goes away
			await connectServer(server.url);
		} catch (e) {
			error = desktopErrorMessage(e);
			opening = null;
			busy = false;
		}
	}

	onMount(() => {
		// the server did not load in the window (the app returned here by itself)
		if (page.url.searchParams.get('error') === 'load_failed') error = t('desktop.error.load_failed');
		void savedServer().then((saved) => {
			if (!saved) return;
			address = displayServer(saved);
			if (page.url.searchParams.has('change')) return;
			opening = address;
			void connect(saved);
		});
	});

	function submit(event: SubmitEvent) {
		event.preventDefault();
		void connect(address);
	}
</script>

<svelte:head><title>{t('desktop.connect.title')} · {t('app.name')}</title></svelte:head>

<AuthShell title={t('desktop.connect.title')} subtitle={t('desktop.connect.subtitle')}>
	{#if opening}
		<div class="flex flex-col items-center gap-3 py-4 text-center">
			<Spinner size={32} />
			<p class="text-sm text-muted">{t('desktop.connect.connecting', { server: opening })}</p>
			<!-- the saved server cannot be opened: back to the form right away, not after the wait times out -->
			<ChangeServerButton />
		</div>
	{:else}
		<form class="flex flex-col gap-4" onsubmit={submit}>
			<TextField
				label={t('desktop.connect.address')}
				hint={t('desktop.connect.hint')}
				placeholder="http://192.168.1.10:8096"
				bind:value={address}
				autocomplete="url"
				spellcheck={false}
				required
			/>
			{#if error}<p class="text-sm text-danger" role="alert">{error}</p>{/if}
			<Button type="submit" variant="primary" size="lg" loading={busy}>{t('desktop.connect.submit')}</Button>
		</form>
	{/if}
</AuthShell>
