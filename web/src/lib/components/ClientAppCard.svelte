<script lang="ts">
	import type { ClientPlatform, ReleaseAsset } from '#lib/client-apps.ts';
	import CopyBlock from '#lib/components/CopyBlock.svelte';
	import { formatBytes, t } from '@kinovna/core';
	import { Badge, Button } from '@kinovna/ui';
	import { Download } from '@lucide/svelte';

	/** One platform on the Apps page: download and installation steps. */
	let { platform, files, recommended = false }: { platform: ClientPlatform; files: ReleaseAsset[]; recommended?: boolean } = $props();

	const key = (suffix: string) => `apps.${platform.id}.${suffix}`;
</script>

<section
	id={platform.id}
	class={['flex flex-col gap-5 rounded-2xl border bg-surface p-6', recommended ? 'border-accent/60 ring-1 ring-accent/30' : 'border-line']}
>
	<header class="flex items-start gap-4">
		<div class="rounded-xl bg-accent/12 p-3 text-accent"><platform.icon size={26} /></div>
		<div class="min-w-0 flex-1">
			<h2 class="flex flex-wrap items-center gap-2 text-lg font-semibold text-text">
				{t(key('title'))}
				{#if recommended}<Badge tone="accent">{t('apps.thisDevice')}</Badge>{/if}
			</h2>
			<p class="mt-0.5 text-sm text-muted">{t(key('description'))}</p>
		</div>
	</header>

	{#if files.length > 0}
		<div class="flex flex-wrap gap-2">
			{#each files as file, index (file.name)}
				<Button href={file.url} variant={index === 0 ? 'primary' : 'secondary'}>
					{#snippet icon()}<Download size={16} />{/snippet}
					{file.name.split('.').pop()?.toUpperCase()} · {formatBytes(file.size)}
				</Button>
			{/each}
		</div>
	{:else}
		<p class="text-sm text-faint">{t('apps.notInRelease')}</p>
	{/if}

	<ol class="flex flex-col gap-3">
		{#each platform.steps as step, index (step.key)}
			<li class="flex gap-3 text-sm">
				<span class="flex size-6 shrink-0 items-center justify-center rounded-full bg-surface-2 text-xs font-semibold text-muted">{index + 1}</span>
				<div class="flex min-w-0 flex-1 flex-col gap-2 pt-0.5">
					<p class="text-text">{t(key(`steps.${step.key}`))}</p>
					{#if step.link && files[0]}<CopyBlock text={files[0].url} />{/if}
					{#if step.command && files.length > 0}<CopyBlock text={step.command(files)} />{/if}
				</div>
			</li>
		{/each}
	</ol>
</section>
