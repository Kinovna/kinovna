<script lang="ts">
	import { session } from '#lib/session.ts';
	import { ApiError, errorMessage, t, unwrap } from '@kinovna/core';
	import { Button, Card, PageHeader, toast } from '@kinovna/ui';
	import { TvMinimal } from '@lucide/svelte';
	import { page } from '$app/state';
	import { untrack } from 'svelte';

	/** Code from the `?code=` link (QR code on a TV) is only confirmed with the button. */
	let code = $state(untrack(() => page.url.searchParams.get('code') ?? ''));
	let busy = $state(false);

	/** Understandable cause by response status (invalid, used code, missing permission). */
	function pairError(e: unknown): string {
		if (!(e instanceof ApiError)) return errorMessage(e);
		if ([404, 410, 422].includes(e.status)) return t('pair.invalid');
		if (e.status === 409) return t('pair.used');
		if (e.status === 403) return t('pair.forbidden');
		return errorMessage(e);
	}

	async function submit(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		try {
			await unwrap(session.client.POST('/api/v1/auth/pair/approve', { body: { code } }));
			toast.success(t('pair.done'));
			code = '';
		} catch (e) {
			toast.error(pairError(e));
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head><title>{t('pair.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('pair.title')} description={t('pair.description')} />
<Card class="max-w-md">
	<form class="flex flex-col items-center gap-6 py-4" onsubmit={submit}>
		<TvMinimal size={48} class="text-accent" />
		<label class="w-full">
			<span class="sr-only">{t('pair.code')}</span>
			<input
				bind:value={code}
				maxlength={12}
				autocomplete="off"
				placeholder="K7Q2PM"
				class="w-full rounded-xl border border-line bg-surface-2 py-4 text-center font-mono text-3xl tracking-[0.4em] text-text uppercase placeholder:text-faint focus:border-accent focus:outline-none"
			/>
		</label>
		<Button type="submit" variant="primary" size="lg" class="w-full" disabled={code.replace(/[\s-]/g, '').length !== 6} loading={busy}>
			{t('pair.submit')}
		</Button>
	</form>
</Card>
