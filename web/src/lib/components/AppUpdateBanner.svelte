<script lang="ts">
	import { session } from '#lib/session.ts';
	import {
		appVersion,
		availableUpdate,
		canSelfUpdate,
		devicePlatform,
		latestClientRelease,
		platformAssets,
		storeManaged,
		t,
		type ClientRelease
	} from '@kinovna/core';
	import { installUpdate, updateErrorMessage, type UpdateProgress } from '@kinovna/desktop';
	import { Spinner, toast } from '@kinovna/ui';
	import { Download, RefreshCw, X } from '@lucide/svelte';

	/** Version the user postponed; the banner returns with the next release. */
	const DISMISSED_KEY = 'kinovna.appUpdate.dismissed';

	const current = appVersion();
	const platform = devicePlatform();
	// the app downloads, installs and restarts itself (desktop 0.1.25+), otherwise a download link
	const selfUpdate = canSelfUpdate();
	let update = $state.raw<ClientRelease | null>(null);
	let dismissed = $state(globalThis.localStorage?.getItem(DISMISSED_KEY) ?? '');
	/** Running in-app update (`null` = not started). */
	let progress = $state.raw<UpdateProgress | null>(null);

	// desktop app only (a browser has nothing to update; a Store install is updated by the Store)
	if (current && !storeManaged()) latestClientRelease(session.client).then((r) => (update = availableUpdate(r, platform, current)));

	const asset = $derived(update ? platformAssets(update, platform)[0] : undefined);
	const percent = $derived(
		progress?.total ? Math.min(100, Math.round((progress.downloaded / progress.total) * 100)) : null
	);

	function later() {
		if (!update) return;
		dismissed = update.version;
		localStorage.setItem(DISMISSED_KEY, update.version);
	}

	async function install() {
		progress = { downloaded: 0 };
		try {
			// on success the app restarts (Windows: the installer starts it again)
			await installUpdate((p) => (progress = p));
		} catch (e) {
			toast.error(updateErrorMessage(e));
		}
		progress = null;
	}
</script>

{#if update && asset && dismissed !== update.version}
	<div class="flex flex-wrap items-center justify-center gap-x-4 gap-y-2 border-b border-accent/40 bg-accent/15 px-4 py-2 text-sm text-text">
		<span>{t('appUpdate.available', { version: update.version, current: current ?? '' })}</span>
		<div class="flex items-center gap-2">
			{#if progress}
				<span class="flex items-center gap-2 px-3 py-1 font-semibold" role="status">
					<Spinner size={16} />
					{percent === 100 ? t('appUpdate.installing') : t('appUpdate.downloading', { percent: percent ?? 0 })}
				</span>
			{:else if selfUpdate}
				<button
					class="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1 font-semibold text-accent-ink hover:brightness-110"
					onclick={install}
				>
					<RefreshCw size={16} />
					{t('appUpdate.update')}
				</button>
			{:else}
				<!-- no target=_blank: desktop up to 0.1.15 dropped new windows, but opens navigation outside the server
				          in the default browser (on_navigation) -->
				<a class="flex items-center gap-1.5 rounded-lg bg-accent px-3 py-1 font-semibold text-accent-ink hover:brightness-110" href={asset.url} rel="noreferrer">
					<Download size={16} />
					{t('appUpdate.download')}
				</a>
			{/if}
			{#if !progress}
				<button class="flex items-center gap-1 rounded-lg px-2 py-1 text-muted hover:text-text" onclick={later}>
					<X size={16} />
					{t('appUpdate.later')}
				</button>
			{/if}
		</div>
	</div>
{/if}
