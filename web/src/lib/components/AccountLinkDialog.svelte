<script lang="ts">
	import { copyText } from '#lib/clipboard.ts';
	import type { AccountLink } from '#lib/account-link.svelte.ts';
	import { errorMessage, t, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Spinner, toast } from '@kinovna/ui';
	import { CircleAlert, Copy, ExternalLink, RotateCcw } from '@lucide/svelte';

	/**
	 * Connects an account at a plugin's service with a code: the user opens the service's page,
	 * enters the code and the dialog waits until the service confirms it.
	 */
	let {
		link,
		service,
		open = $bindable(false),
		onconnected
	}: { link: AccountLink; service: string; open?: boolean; onconnected: () => void } = $props();

	let code = $state.raw<Schemas['AccountLinkStartDto'] | null>(null);
	let failure = $state<string | null>(null);
	let attempt = $state(0);

	/** Starts linking and polls in the code's interval until it is decided (stops when closed). */
	function linking(_node: HTMLElement) {
		let timer: ReturnType<typeof setTimeout> | undefined;
		let stopped = false;
		code = null;
		failure = null;

		async function poll(interval: number) {
			if (stopped) return;
			try {
				const status = await link.poll();
				if (stopped) return;
				if (status.state === 'connected') {
					toast.success(t('myPlugins.connectedAs', { account: status.account ?? service }));
					open = false;
					onconnected();
					return;
				}
				if (status.state !== 'pending') {
					failure = status.message ?? t('myPlugins.linkFailed');
					return;
				}
			} catch (e) {
				if (stopped) return;
				failure = errorMessage(e);
				return;
			}
			timer = setTimeout(() => poll(interval), interval * 1000);
		}

		void (async () => {
			try {
				const started = await link.start();
				if (stopped) return;
				code = started;
				timer = setTimeout(() => poll(started.interval), started.interval * 1000);
			} catch (e) {
				if (!stopped) failure = errorMessage(e);
			}
		})();

		return () => {
			stopped = true;
			clearTimeout(timer);
		};
	}

	async function copy() {
		if (!code) return;
		try {
			await copyText(code.user_code);
			toast.success(t('myPlugins.codeCopied'));
		} catch {
			toast.error(t('errors.unknown'));
		}
	}
</script>

<Dialog bind:open title={t('myPlugins.linkTitle', { service })} size="sm">
	{#key attempt}
		<div class="flex flex-col items-center gap-5 py-2 text-center" {@attach linking}>
			{#if failure}
				<CircleAlert size={36} class="text-danger" />
				<p class="text-sm text-text">{failure}</p>
				<Button variant="primary" onclick={() => attempt++}>
					{#snippet icon()}<RotateCcw size={16} />{/snippet}
					{t('myPlugins.retry')}
				</Button>
			{:else if code === null}
				<div class="py-8 text-accent"><Spinner size={28} /></div>
			{:else}
				<p class="text-sm text-muted">{t('myPlugins.linkStep1', { service })}</p>
				<a
					href={code.verification_url}
					target="_blank"
					rel="noopener noreferrer"
					class="inline-flex items-center gap-2 font-semibold text-accent hover:underline"
				>
					{code.verification_url}<ExternalLink size={16} />
				</a>
				<p class="text-sm text-muted">{t('myPlugins.linkStep2')}</p>
				<button
					class="flex items-center gap-3 rounded-xl border border-line bg-surface-2 px-6 py-3 font-mono text-3xl font-bold tracking-[0.3em] text-text hover:border-accent"
					onclick={copy}
					aria-label={t('myPlugins.copyCode')}
				>
					{code.user_code}<Copy size={18} class="text-muted" />
				</button>
				<p class="flex items-center gap-2 text-sm text-muted"><Spinner size={14} />{t('myPlugins.waiting')}</p>
			{/if}
		</div>
	{/key}
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
	{/snippet}
</Dialog>
