<script lang="ts">
	import { CLIENT_PLATFORMS, detectPlatform, latestRelease, platformFiles, type Release } from '#lib/client-apps.ts';
	import ClientAppCard from '#lib/components/ClientAppCard.svelte';
	import CopyBlock from '#lib/components/CopyBlock.svelte';
	import { session } from '#lib/session.ts';
	import { formatDateTime, t } from '@kinovna/core';
	import { Button, Card, PageHeader, Spinner } from '@kinovna/ui';
	import { ExternalLink, RotateCcw, TriangleAlert } from '@lucide/svelte';

	let release = $state.raw<Release | null>(null);
	let failed = $state(false);

	async function load() {
		failed = false;
		try {
			release = await latestRelease();
		} catch {
			failed = true;
		}
	}
	load();

	/** This device's platform goes first. */
	const current = detectPlatform();
	const platforms = [...CLIENT_PLATFORMS].sort((a, b) => Number(b.id === current) - Number(a.id === current));
	/** Address the apps want on first launch. */
	const serverUrl = location.origin;
</script>

<svelte:head><title>{t('apps.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('apps.title')} description={t('apps.description')}>
	{#snippet actions()}
		{#if release}
			<Button href={release.pageUrl} variant="ghost">
				{#snippet icon()}<ExternalLink size={16} />{/snippet}
				{t('apps.allFiles')}
			</Button>
		{/if}
	{/snippet}
</PageHeader>

<div class="flex flex-col gap-6">
	<Card title={t('apps.serverTitle')} description={t('apps.serverDescription')}>
		<CopyBlock text={serverUrl} class="max-w-xl" />
	</Card>

	{#if failed}
		<Card>
			<div class="flex flex-col items-center gap-4 py-6 text-center">
				<TriangleAlert size={32} class="text-danger" />
				<p class="text-sm text-text">{t('apps.loadFailed')}</p>
				<Button onclick={load}>
					{#snippet icon()}<RotateCcw size={16} />{/snippet}
					{t('common.retry')}
				</Button>
			</div>
		</Card>
	{:else if release === null}
		<div class="flex justify-center py-12 text-accent"><Spinner size={28} /></div>
	{:else}
		<p class="text-sm text-muted">
			{t('apps.version', { version: release.version, date: formatDateTime(release.publishedAt) })}
		</p>
		<div class="grid gap-6 xl:grid-cols-2">
			{#each platforms as platform (platform.id)}
				<ClientAppCard {platform} files={platformFiles(platform, release)} recommended={platform.id === current} />
			{/each}
		</div>
	{/if}
</div>
