<script lang="ts">
	import { describeSchedule } from '#lib/cron.ts';
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, errorMessage, formatDateTime, formatDuration, i18n, t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button, Spinner, toast } from '@kinovna/ui';
	import { CalendarClock, ChevronDown, Play } from '@lucide/svelte';
	import ScheduleDialog from './ScheduleDialog.svelte';

	type Task = Schemas['TaskDto'];
	type Run = Schemas['TaskRunDto'];

	let { task, onchange }: { task: Task; onchange: () => void } = $props();

	let starting = $state(false);
	let scheduleOpen = $state(false);
	let savingSchedule = $state(false);
	let history = $state.raw<Run[] | null>(null);
	let historyOpen = $state(false);

	let progress = $derived(task.running?.progress ?? null);
	// built-in tasks are translated by ID, extension tasks bring their own text
	let name = $derived(i18n.has(`tasks.name.${task.id}`) ? t(`tasks.name.${task.id}`) : (task.name ?? task.id));
	let about = $derived(i18n.has(`tasks.about.${task.id}`) ? t(`tasks.about.${task.id}`) : (task.description ?? ''));

	function duration(run: Run): string | null {
		if (!run.finished_at) return null;
		return formatDuration(new Date(run.finished_at).getTime() - new Date(run.started_at).getTime());
	}

	/** Translated outcome from the counts; errors and unknown results keep the server text. */
	function outcome(run: Run): string | null {
		const result = run.result as Record<string, string | number> | null | undefined;
		if (run.status !== 'completed' || !result) return run.message ?? null;
		const key = `tasks.result.${result.key ?? task.id}`;
		return i18n.has(key) ? t(key, result) : (run.message ?? null);
	}

	function tone(status: string) {
		return status === 'completed' ? 'success' : status === 'failed' ? 'danger' : 'info';
	}

	async function runNow() {
		starting = true;
		try {
			await unwrap(session.client.POST('/api/v1/admin/tasks/{id}/run', { params: { path: { id: task.id } } }));
			toast.success(t('tasks.started'));
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			starting = false;
		}
	}

	async function saveSchedule(schedule: string) {
		savingSchedule = true;
		try {
			await unwrap(
				session.client.PUT('/api/v1/admin/tasks/{id}/schedule', { params: { path: { id: task.id } }, body: { schedule } })
			);
			toast.success(t('tasks.scheduleSaved'));
			scheduleOpen = false;
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			savingSchedule = false;
		}
	}

	async function toggleHistory() {
		historyOpen = !historyOpen;
		if (!historyOpen) return;
		try {
			history = await unwrap(session.client.GET('/api/v1/admin/tasks/{id}/history', { params: { path: { id: task.id } } }));
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
</script>

{#snippet runLine(run: Run)}
	<span class="flex flex-wrap items-center gap-2">
		<Badge tone={tone(run.status)}>{t(`tasks.status.${run.status}`)}</Badge>
		<span>{formatDateTime(run.started_at)}</span>
	</span>
	<span class="mt-1 block text-xs text-faint">
		{[t(`tasks.trigger.${run.trigger}`), duration(run) && t('tasks.took', { duration: duration(run) ?? '' })].filter(Boolean).join(' · ')}
	</span>
	{#if outcome(run)}
		<span class={['mt-1 block text-xs', run.status === 'failed' ? 'text-danger' : 'text-muted']}>{outcome(run)}</span>
	{/if}
{/snippet}

<article class="rounded-2xl border border-line bg-surface p-5">
	<header class="flex flex-wrap items-start gap-3">
		<div class="min-w-0 flex-1">
			<h3 class="font-semibold text-text">{name}</h3>
			<p class="mt-1 text-sm text-muted">{about}</p>
		</div>
		<div class="flex gap-1">
			{#if session.can(PERMISSIONS.tasksSchedule)}
				<Button size="sm" variant="ghost" onclick={() => (scheduleOpen = true)} title={t('tasks.editSchedule')}>
					{#snippet icon()}<CalendarClock size={16} />{/snippet}
				</Button>
			{/if}
			{#if session.can(PERMISSIONS.tasksRun)}
				<Button size="sm" variant="primary" loading={starting} disabled={!!task.running} onclick={runNow}>
					{#snippet icon()}<Play size={14} class="fill-current" />{/snippet}
					{t('tasks.runNow')}
				</Button>
			{/if}
		</div>
	</header>

	{#if task.running}
		<div class="mt-4">
			<div class="flex items-center gap-2 text-sm text-accent">
				<Spinner size={14} />{t('tasks.running')}{#if progress !== null}&nbsp;{Math.round(progress * 100)} %{/if}
			</div>
			<div class="mt-2 h-1.5 overflow-hidden rounded-full bg-surface-3">
				<div class="h-full rounded-full bg-accent transition-[width]" style:width="{Math.round((progress ?? 0) * 100)}%"></div>
			</div>
		</div>
	{/if}

	<dl class="mt-4 grid gap-3 text-sm sm:grid-cols-2">
		<div>
			<dt class="text-xs font-semibold tracking-wider text-faint uppercase">{t('tasks.lastRun')}</dt>
			<dd class="mt-1 text-text">
				{#if task.last_run}{@render runLine(task.last_run)}{:else}<span class="text-muted">{t('tasks.never')}</span>{/if}
			</dd>
		</div>
		<div>
			<dt class="text-xs font-semibold tracking-wider text-faint uppercase">{t('tasks.nextRun')}</dt>
			<dd class="mt-1 text-text">
				{task.next_run ? formatDateTime(task.next_run) : '–'}
				<span class="block text-xs text-faint">{describeSchedule(task.schedule)}</span>
			</dd>
		</div>
	</dl>

	<button class="mt-4 inline-flex items-center gap-1 text-sm text-muted hover:text-text" onclick={toggleHistory} aria-expanded={historyOpen}>
		{t('tasks.history')}
		<ChevronDown size={16} class={['transition-transform', { 'rotate-180': historyOpen }]} />
	</button>
	{#if historyOpen}
		<ul class="mt-2 flex flex-col gap-2 border-t border-line pt-3 text-sm">
			{#each history ?? [] as run (run.started_at)}
				<li class="rounded-lg bg-surface-2 px-3 py-2">{@render runLine(run)}</li>
			{:else}
				<li class="text-muted">{history === null ? t('common.loading') : t('tasks.noHistory')}</li>
			{/each}
		</ul>
	{/if}
</article>

{#if scheduleOpen}
	<ScheduleDialog
		bind:open={scheduleOpen}
		title={`${t('tasks.editSchedule')} – ${name}`}
		schedule={task.schedule}
		busy={savingSchedule}
		onsave={saveSchedule}
	/>
{/if}
