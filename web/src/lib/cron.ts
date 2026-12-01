import { i18n, t } from '@kinovna/core';

/** Schedule presets offered in the editor; anything else stays a raw cron expression. */
export type ScheduleKind = 'manual' | 'daily' | 'weekly' | 'interval' | 'custom';

export interface Schedule {
	kind: ScheduleKind;
	/** `HH:MM` for daily and weekly. */
	time: string;
	/** `Mon`…`Sun` for weekly (cron day names are unambiguous across implementations). */
	weekday: string;
	/** Hours for interval. */
	hours: number;
	/** The expression itself for custom. */
	cron: string;
}

export const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as const;

const pad = (n: number) => String(n).padStart(2, '0');
const isNumber = (s: string) => /^\d+$/.test(s);

/** Six-field cron (`s m h day month weekday`) → editor preset. */
export function parseSchedule(expr: string): Schedule {
	const base: Schedule = { kind: 'custom', time: '04:00', weekday: 'Mon', hours: 6, cron: expr.trim() };
	const parts = expr.trim().split(/\s+/);
	if (expr.trim() === '') return { ...base, kind: 'manual' };
	if (parts.length !== 6) return base;
	const [sec, min, hour, day, month, weekday] = parts;
	if (sec !== '0' || day !== '*' || month !== '*') return base;
	if (isNumber(min) && isNumber(hour)) {
		const time = `${pad(Number(hour))}:${pad(Number(min))}`;
		if (weekday === '*') return { ...base, kind: 'daily', time };
		const name = WEEKDAYS.find((d) => d.toLowerCase() === weekday.toLowerCase());
		if (name) return { ...base, kind: 'weekly', time, weekday: name };
	}
	const every = /^\*\/(\d+)$/.exec(hour);
	if (min === '0' && every && weekday === '*') return { ...base, kind: 'interval', hours: Number(every[1]) };
	return base;
}

/** Editor preset → six-field cron (empty = manual only). */
export function buildSchedule(s: Schedule): string {
	const [h, m] = s.time.split(':').map(Number);
	switch (s.kind) {
		case 'manual':
			return '';
		case 'daily':
			return `0 ${m} ${h} * * *`;
		case 'weekly':
			return `0 ${m} ${h} * * ${s.weekday}`;
		case 'interval':
			return `0 0 */${Math.min(Math.max(Math.round(s.hours), 1), 23)} * * *`;
		case 'custom':
			return s.cron.trim();
	}
}

/** Localized weekday name for `Mon`…`Sun` (2024-01-01 was a Monday). */
export function weekdayName(day: string): string {
	const index = WEEKDAYS.indexOf(day as (typeof WEEKDAYS)[number]);
	const date = new Date(Date.UTC(2024, 0, 1 + Math.max(index, 0)));
	return new Intl.DateTimeFormat(i18n.locale, { weekday: 'long', timeZone: 'UTC' }).format(date);
}

/** Human-readable schedule ("Every day at 04:00"). */
export function describeSchedule(expr: string): string {
	const s = parseSchedule(expr);
	switch (s.kind) {
		case 'manual':
			return t('tasks.describe.manual');
		case 'daily':
			return t('tasks.describe.daily', { time: s.time });
		case 'weekly':
			return t('tasks.describe.weekly', { weekday: weekdayName(s.weekday), time: s.time });
		case 'interval':
			return t('tasks.describe.interval', { count: s.hours });
		case 'custom':
			return t('tasks.describe.custom', { cron: s.cron });
	}
}
