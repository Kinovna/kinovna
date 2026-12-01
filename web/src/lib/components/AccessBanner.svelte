<script lang="ts">
	import { page } from '$app/state';
	import { session } from '#lib/session.ts';
	import { formatDate, t } from '@kinovna/core';
	import { CalendarClock } from '@lucide/svelte';

	/** Warning about access (subscription) that is about to expire or has expired. */
	const SOON_MS = 7 * 86_400_000;

	const state = $derived.by(() => {
		const access = session.access;
		if (!access) return null;
		const left = new Date(access.until).getTime() - Date.now();
		if (access.expired) return 'expired';
		if (left <= 0) return 'grace';
		return left <= SOON_MS ? 'soon' : null;
	});
	const link = $derived(session.access?.renew_link ?? null);
</script>

{#if state && session.access}
	<div
		class={[
			'flex flex-wrap items-center justify-center gap-x-4 gap-y-2 border-b px-4 py-2 text-sm text-text',
			state === 'soon' ? 'border-accent/40 bg-accent/15' : 'border-danger/40 bg-danger/15'
		]}
	>
		<span class="flex items-center gap-2">
			<CalendarClock size={16} class="shrink-0" />
			{t(`access.${state}`, { date: formatDate(session.access.until), blocksAt: formatDate(session.access.blocks_at) })}
		</span>
		{#if link && page.url.pathname !== link}
			<a class="rounded-lg bg-accent px-3 py-1 font-semibold text-accent-ink hover:brightness-110" href={link}>{t('access.renew')}</a>
		{/if}
	</div>
{/if}
