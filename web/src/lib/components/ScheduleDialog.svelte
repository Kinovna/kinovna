<script lang="ts">
	import { WEEKDAYS, buildSchedule, describeSchedule, parseSchedule, weekdayName, type ScheduleKind } from '#lib/cron.ts';
	import { t } from '@kinovna/core';
	import { Button, Dialog, SelectField, TextField } from '@kinovna/ui';

	/** Editor for a task schedule: presets like Jellyfin's triggers, or a raw cron expression. */
	let {
		open = $bindable(false),
		title,
		schedule,
		busy = false,
		onsave
	}: {
		open?: boolean;
		title: string;
		schedule: string;
		busy?: boolean;
		onsave: (schedule: string) => void;
	} = $props();

	// svelte-ignore state_referenced_locally
	let form = $state(parseSchedule(schedule));

	let kinds = $derived(
		(['manual', 'daily', 'weekly', 'interval', 'custom'] as ScheduleKind[]).map((k) => ({ value: k, label: t(`tasks.kind.${k}`) }))
	);
	let weekdays = $derived(WEEKDAYS.map((d) => ({ value: d, label: weekdayName(d) })));
	let result = $derived(buildSchedule(form));

	function save(event: SubmitEvent) {
		event.preventDefault();
		onsave(result);
	}
</script>

<Dialog bind:open {title}>
	<form id="schedule-form" class="flex flex-col gap-4" onsubmit={save}>
		<SelectField label={t('tasks.schedule')} options={kinds} bind:value={form.kind} />
		{#if form.kind === 'weekly'}
			<SelectField label={t('tasks.weekday')} options={weekdays} bind:value={form.weekday} />
		{/if}
		{#if form.kind === 'daily' || form.kind === 'weekly'}
			<TextField label={t('tasks.time')} type="time" bind:value={form.time} required />
		{/if}
		{#if form.kind === 'interval'}
			<TextField label={t('tasks.everyHours')} type="number" min="1" max="23" bind:value={() => String(form.hours), (v) => (form.hours = Number(v))} required />
		{/if}
		{#if form.kind === 'custom'}
			<TextField label={t('tasks.cron')} hint={t('tasks.cronHint')} bind:value={form.cron} required class="font-mono" />
		{/if}
		<p class="text-sm text-muted">{describeSchedule(result)}</p>
	</form>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button type="submit" form="schedule-form" variant="primary" loading={busy}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
