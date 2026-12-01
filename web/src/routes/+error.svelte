<script lang="ts">
	import Logo from '#lib/components/Logo.svelte';
	import { t } from '@kinovna/core';
	import { Button } from '@kinovna/ui';
	import { invalidateAll } from '$app/navigation';
	import { page } from '$app/state';
</script>

<svelte:head><title>{page.status} · {t('app.name')}</title></svelte:head>

<main class="flex min-h-screen flex-col items-center justify-center gap-6 p-6 text-center">
	<Logo size="lg" />
	<p class="text-6xl font-bold text-accent">{page.status}</p>
	<p class="max-w-md text-lg text-text">{page.error?.message ?? t('errors.unknown')}</p>
	<div class="flex gap-2">
		<Button href="/">{t('nav.home')}</Button>
		<Button variant="primary" onclick={() => invalidateAll()}>{t('common.retry')}</Button>
	</div>
</main>
