<script lang="ts">
	import { notifications, notificationsPanel } from '#lib/notifications.svelte.ts';
	import { errorMessage, formatDateTime, t, type Notification } from '@kinovna/core';
	import { confirm, toast } from '@kinovna/ui';
	import { Bell, CheckCheck, Trash2, X } from '@lucide/svelte';
	import { goto } from '$app/navigation';

	/** Notifications panel on the right: newest first, a click marks as read and opens the link. */

	async function attempt(action: () => Promise<unknown>) {
		try {
			await action();
		} catch (e) {
			toast.error(errorMessage(e));
			// the server state differs from what the client thought
			await notifications.load().catch(() => {});
		}
	}

	async function open(n: Notification) {
		void attempt(() => notifications.markRead(n));
		if (n.link) {
			notificationsPanel.open = false;
			await goto(n.link);
		}
	}

	async function clear() {
		const ok = await confirm({
			title: t('notifications.clearConfirm'),
			message: t('notifications.clearConfirmMessage'),
			confirmLabel: t('notifications.clear'),
			danger: true
		});
		if (ok) await attempt(() => notifications.clear());
	}

	/** Fresh list on open (even if the live connection dropped). */
	function refresh(_node: HTMLElement) {
		void notifications.load().catch(() => {});
	}

	function onkeydown(e: KeyboardEvent) {
		if (e.key === 'Escape' && notificationsPanel.open) notificationsPanel.open = false;
	}
</script>

<svelte:window {onkeydown} />

{#if notificationsPanel.open}
	<button
		class="fixed inset-0 z-40 bg-black/50"
		aria-label={t('common.close')}
		onclick={() => (notificationsPanel.open = false)}
	></button>
	<section
		{@attach refresh}
		class="fixed inset-y-0 right-0 z-50 flex w-full max-w-sm flex-col border-l border-line bg-surface shadow-2xl"
		aria-label={t('notifications.title')}
	>
		<header class="flex items-center gap-2 border-b border-line px-4 py-3">
			<h2 class="flex-1 text-lg font-semibold">{t('notifications.title')}</h2>
			<button
				class="rounded-lg p-2 text-muted hover:bg-surface-2 hover:text-text disabled:opacity-40"
				aria-label={t('notifications.readAll')}
				title={t('notifications.readAll')}
				disabled={notifications.unread === 0}
				onclick={() => attempt(() => notifications.readAll())}
			>
				<CheckCheck size={18} />
			</button>
			<button
				class="rounded-lg p-2 text-muted hover:bg-surface-2 hover:text-danger disabled:opacity-40"
				aria-label={t('notifications.clear')}
				title={t('notifications.clear')}
				disabled={notifications.items.length === 0}
				onclick={clear}
			>
				<Trash2 size={18} />
			</button>
			<button
				class="rounded-lg p-2 text-muted hover:bg-surface-2 hover:text-text"
				aria-label={t('common.close')}
				onclick={() => (notificationsPanel.open = false)}
			>
				<X size={18} />
			</button>
		</header>
		{#if notifications.items.length === 0}
			<div class="flex flex-1 flex-col items-center justify-center gap-3 p-8 text-center text-sm text-muted">
				<Bell size={32} class="text-faint" />
				{t('notifications.empty')}
			</div>
		{:else}
			<ul class="flex-1 overflow-y-auto">
				{#each notifications.items as n (n.id)}
					<li class="group relative border-b border-line">
						<button
							class={['flex w-full gap-3 px-4 py-3 text-left transition-colors hover:bg-surface-2', n.link ? 'cursor-pointer' : 'cursor-default']}
							onclick={() => open(n)}
						>
							<span class={['mt-1.5 size-2 shrink-0 rounded-full', n.read ? 'bg-transparent' : 'bg-accent']}></span>
							<span class="min-w-0 flex-1 pr-6">
								<span class={['block text-sm', n.read ? 'text-muted' : 'font-semibold text-text']}>{n.title}</span>
								{#if n.body}<span class="mt-0.5 block text-sm whitespace-pre-line text-muted">{n.body}</span>{/if}
								<span class="mt-1 block text-xs text-faint">{formatDateTime(n.created_at)}</span>
							</span>
						</button>
						<button
							class="absolute top-2.5 right-2 rounded-lg p-1.5 text-faint opacity-0 group-hover:opacity-100 hover:bg-surface-3 hover:text-danger focus:opacity-100"
							aria-label={t('notifications.remove')}
							title={t('notifications.remove')}
							onclick={() => attempt(() => notifications.remove(n))}
						>
							<X size={14} />
						</button>
					</li>
				{/each}
			</ul>
		{/if}
	</section>
{/if}
