<script lang="ts">
	import { t, type Schemas } from '@kinovna/core';
	import { Button, Dialog, TextField } from '@kinovna/ui';

	/** User's access (subscription) until: date, quick extension and removing the restriction. */
	let {
		open = $bindable(false),
		user,
		onsave
	}: {
		open?: boolean;
		user: Schemas['UserDto'] | null;
		/** Saves the new date (ISO, `null` = unrestricted); `true` = saved. */
		onsave: (until: string | null) => Promise<boolean>;
	} = $props();

	const DAY = 86_400_000;

	/** `yyyy-mm-dd` in local time. */
	function dateValue(d: Date): string {
		const pad = (n: number) => String(n).padStart(2, '0');
		return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
	}

	// the user's date on every open, then the form changes it
	let date = $derived(open && user?.access_until ? dateValue(new Date(user.access_until)) : '');
	let busy = $state(false);

	/** Extension from the later of the access date and today. */
	function extend(days: number) {
		const current = date ? new Date(`${date}T12:00:00`).getTime() : 0;
		date = dateValue(new Date(Math.max(current, Date.now()) + days * DAY));
	}

	async function save(event: SubmitEvent) {
		event.preventDefault();
		busy = true;
		// end of the chosen day in local time
		const until = date ? new Date(`${date}T23:59:59`).toISOString() : null;
		if (await onsave(until)) open = false;
		busy = false;
	}
</script>

<Dialog bind:open title={t('users.accessTitle', { name: user?.username ?? '' })} size="sm">
	<form id="user-access" class="flex flex-col gap-4" onsubmit={save}>
		<TextField label={t('users.accessDate')} type="date" bind:value={date} hint={t('users.accessHint')} />
		<div class="flex flex-wrap gap-2">
			{#each [30, 5] as days (days)}
				<Button size="sm" variant="ghost" onclick={() => extend(days)}>{t('users.accessAdd', { days })}</Button>
			{/each}
			<Button size="sm" variant="ghost" onclick={() => (date = '')}>{t('users.accessUnlimited')}</Button>
		</div>
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form="user-access" variant="primary" loading={busy}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
