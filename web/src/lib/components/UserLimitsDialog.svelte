<script lang="ts">
	import { t, type Schemas } from '@kinovna/core';
	import { Button, Dialog, TextField } from '@kinovna/ui';

	type Limits = Pick<Schemas['UpdateUser'], 'list_rate_limit' | 'max_streams'>;

	/** User's exceptions from the general limits: videos at once and library pages per minute. */
	let {
		open = $bindable(false),
		user,
		onsave
	}: {
		open?: boolean;
		user: Schemas['UserDto'] | null;
		/** Saves the limits (`null` = the general one, 0 = unlimited); `true` = saved. */
		onsave: (limits: Limits) => Promise<boolean>;
	} = $props();

	const text = (value: number | null | undefined) => (open && value != null ? String(value) : '');
	/** Empty field = `null`; a number input binds a number, not a text. */
	const number = (value: string | number | null) => (value == null || value === '' ? null : Number(value));

	// the user's limits on every open, then the form changes them
	let streams = $derived(text(user?.max_streams));
	let pages = $derived(text(user?.list_rate_limit));
	let busy = $state(false);

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		if (await onsave({ max_streams: number(streams), list_rate_limit: number(pages) })) open = false;
		busy = false;
	}
</script>

<Dialog bind:open title={t('users.limitTitle', { name: user?.username ?? '' })} size="sm">
	<form id="user-limits" class="flex flex-col gap-4" onsubmit={save}>
		<p class="text-sm text-muted">{t('users.limitHint')}</p>
		<TextField label={t('users.limitStreams')} type="number" min={0} max={100} step={1} bind:value={streams} placeholder={t('users.limitGeneral')} />
		<TextField label={t('users.limitPages')} type="number" min={0} max={6000} step={1} bind:value={pages} placeholder={t('users.limitGeneral')} />
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form="user-limits" variant="primary" loading={busy}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
