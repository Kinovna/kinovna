<script lang="ts">
	import { notifications, notificationsPanel } from '#lib/notifications.svelte.ts';
	import { t } from '@kinovna/core';
	import { Bell } from '@lucide/svelte';

	/** Bell with the unread count; opens the notifications panel. */
	let unread = $derived(notifications.unread);
</script>

<button
	class="relative rounded-lg p-2 text-muted hover:bg-surface-2 hover:text-text"
	aria-label={unread ? `${t('notifications.open')} (${t('notifications.unread', { count: unread })})` : t('notifications.open')}
	title={t('notifications.open')}
	onclick={() => (notificationsPanel.open = true)}
>
	<Bell size={18} />
	{#if unread}
		<span
			class="absolute -top-0.5 -right-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-accent px-1 text-[10px] leading-none font-bold text-accent-ink tabular-nums"
		>
			{unread > 99 ? '99+' : unread}
		</span>
	{/if}
</button>
